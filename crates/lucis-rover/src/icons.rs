//! Native shell icons and thumbnails, loaded on a small pool of COM worker threads and cached as
//! textures. Most files share an icon per extension; executables, shortcuts and icon files get
//! their own, and the larger icon views ask the shell for real thumbnails.

use std::{
    cell::RefCell,
    collections::HashMap,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
};

use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions};
use lucis_rover_core::entry::Entry;

use crate::app::Msg;

const WORKERS: usize = 2;
/// Pending requests beyond this are dropped (oldest first); they're asked for again if still visible.
const MAX_QUEUE: usize = 400;
/// Thumbnails are per-file, so they're evicted wholesale once this many are cached.
const MAX_THUMBS: usize = 1500;

/// Extensions whose icon is embedded in or specific to each file.
const PER_FILE: &[&str] = &[
    "exe",
    "ico",
    "lnk",
    "url",
    "cur",
    "ani",
    "scr",
    "msc",
    "appref-ms",
    "cpl",
];

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Key {
    Ext(String),
    File(PathBuf),
    Thumb(PathBuf, u32),
}

enum Slot {
    Pending,
    Ready(TextureHandle),
    Failed,
}

type Queue = Arc<(Mutex<Vec<Key>>, Condvar)>;

#[derive(Default)]
pub(crate) struct Icons {
    map: HashMap<Key, Slot>,
    wanted: RefCell<Vec<Key>>,
    queue: Option<Queue>,
    thumbs: usize,
}

impl Icons {
    /// The texture for `e`, or `None` to paint the built-in fallback. `thumb` is the requested
    /// thumbnail edge in physical pixels (0 for a plain icon).
    pub fn texture(&self, e: &Entry, thumb: u32) -> Option<TextureId> {
        if e.is_dir {
            return None;
        }
        let key = if thumb > 0 {
            Key::Thumb(e.path.clone(), thumb)
        } else if PER_FILE.contains(&e.extension.as_str()) {
            Key::File(e.path.clone())
        } else {
            Key::Ext(e.extension.clone())
        };
        match self.map.get(&key) {
            Some(Slot::Ready(t)) => Some(t.id()),
            Some(_) => {
                // A thumbnail still loading falls back to the extension icon if we have it.
                if thumb > 0 {
                    return self.texture(e, 0);
                }
                None
            }
            None => {
                self.wanted.borrow_mut().push(key);
                if thumb > 0 {
                    return self.texture(e, 0);
                }
                None
            }
        }
    }

    /// The shell's image for any path (a drive, a special folder) at `size` physical pixels.
    pub fn path_image(&self, path: &Path, size: u32) -> Option<TextureId> {
        let key = Key::Thumb(path.to_path_buf(), size);
        match self.map.get(&key) {
            Some(Slot::Ready(t)) => Some(t.id()),
            Some(_) => None,
            None => {
                self.wanted.borrow_mut().push(key);
                None
            }
        }
    }

    /// Queues icons asked for during this frame.
    pub fn flush(&mut self, tx: &std::sync::mpsc::Sender<Msg>, ctx: &egui::Context) {
        let wanted = std::mem::take(self.wanted.get_mut());
        if wanted.is_empty() {
            return;
        }
        let queue = self
            .queue
            .get_or_insert_with(|| start_workers(tx.clone(), ctx.clone()));
        let (lock, cvar) = &**queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        for key in wanted {
            if self.map.contains_key(&key) {
                continue;
            }
            self.map.insert(key.clone(), Slot::Pending);
            q.push(key);
        }
        if q.len() > MAX_QUEUE {
            let drop = q.len() - MAX_QUEUE;
            for k in q.drain(..drop) {
                self.map.remove(&k);
            }
        }
        cvar.notify_all();
    }

    pub fn loaded(&mut self, ctx: &egui::Context, key: Key, image: Option<ColorImage>) {
        let slot = match image {
            Some(img) => {
                if matches!(key, Key::Thumb(..)) {
                    self.thumbs += 1;
                    if self.thumbs > MAX_THUMBS {
                        self.map.retain(|k, _| !matches!(k, Key::Thumb(..)));
                        self.thumbs = 1;
                    }
                }
                Slot::Ready(ctx.load_texture(format!("icon:{key:?}"), img, TextureOptions::LINEAR))
            }
            None => Slot::Failed,
        };
        self.map.insert(key, slot);
    }

    /// Forgets per-file icons and thumbnails (after a refresh the files may have changed).
    pub fn forget_files(&mut self, dir: &Path) {
        self.map.retain(|k, _| match k {
            Key::Ext(_) => true,
            Key::File(p) | Key::Thumb(p, _) => p.parent() != Some(dir),
        });
    }
}

fn start_workers(tx: std::sync::mpsc::Sender<Msg>, ctx: egui::Context) -> Queue {
    let queue: Queue = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
    for i in 0..WORKERS {
        let (queue, tx, ctx) = (queue.clone(), tx.clone(), ctx.clone());
        let _ = std::thread::Builder::new()
            .name(format!("icons-{i}"))
            .spawn(move || {
                shell::init_thread();
                loop {
                    let key = {
                        let (lock, cvar) = &*queue;
                        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            // Newest first: those are the rows on screen right now.
                            if let Some(k) = q.pop() {
                                break k;
                            }
                            q = cvar.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let image = match &key {
                        Key::Ext(ext) => shell::extension_icon(ext),
                        Key::File(p) => shell::file_icon(p),
                        Key::Thumb(p, size) => shell::thumbnail(p, *size),
                    };
                    if tx.send(Msg::Icon(key, image)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
    }
    queue
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) mod shell {
    use std::{ffi::c_void, mem::size_of, path::Path};

    use eframe::egui::ColorImage;
    use windows::{
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::{
                BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
                GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
            },
            Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES},
            System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx},
            UI::{
                Shell::{
                    IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON,
                    SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SIIGBF_BIGGERSIZEOK,
                    SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
                },
                WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
            },
        },
        core::PCWSTR,
    };

    use super::wide;

    pub fn init_thread() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
    }

    pub fn extension_icon(ext: &str) -> Option<ColorImage> {
        let name = if ext.is_empty() {
            "file".to_owned()
        } else {
            format!("file.{ext}")
        };
        icon_for(Path::new(&name), true)
    }

    pub fn file_icon(path: &Path) -> Option<ColorImage> {
        icon_for(path, false)
    }

    fn icon_for(path: &Path, by_type: bool) -> Option<ColorImage> {
        let w = wide(path.as_os_str());
        let mut info = SHFILEINFOW::default();
        let mut flags = SHGFI_ICON | SHGFI_LARGEICON;
        let mut attrs = FILE_FLAGS_AND_ATTRIBUTES(0);
        if by_type {
            flags |= SHGFI_USEFILEATTRIBUTES;
            attrs = FILE_ATTRIBUTE_NORMAL;
        }
        let ok = unsafe {
            SHGetFileInfoW(
                PCWSTR(w.as_ptr()),
                attrs,
                Some(&mut info),
                size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        if ok == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let img = unsafe { hicon_to_image(info.hIcon) };
        unsafe {
            let _ = DestroyIcon(info.hIcon);
        }
        img
    }

    pub fn thumbnail(path: &Path, size: u32) -> Option<ColorImage> {
        shell_image(path, size, false)
    }

    /// A real thumbnail (PDF page, video frame, album art), never the file type's icon.
    pub fn thumbnail_only(path: &Path, size: u32) -> Option<ColorImage> {
        shell_image(path, size, true)
    }

    fn shell_image(path: &Path, size: u32, only_thumbnail: bool) -> Option<ColorImage> {
        let w = wide(path.as_os_str());
        let mut flags = SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK;
        if only_thumbnail {
            flags |= SIIGBF_THUMBNAILONLY;
        }
        unsafe {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
            let s = size as i32;
            let bmp = factory.GetImage(SIZE { cx: s, cy: s }, flags).ok()?;
            let img = bitmap_pixels(bmp).map(|(w, h, mut px)| {
                // Photos often come back with an empty alpha channel.
                if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                    px.as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .for_each(|p| p[3] = 255);
                }
                ColorImage::from_rgba_premultiplied([w, h], &px)
            });
            let _ = DeleteObject(bmp.into());
            img
        }
    }

    unsafe fn hicon_to_image(icon: HICON) -> Option<ColorImage> {
        let mut ii = ICONINFO::default();
        unsafe { GetIconInfo(icon, &mut ii) }.ok()?;
        let color = unsafe { bitmap_pixels(ii.hbmColor) };
        let mask = unsafe { bitmap_pixels(ii.hbmMask) };
        unsafe {
            let _ = DeleteObject(ii.hbmColor.into());
            let _ = DeleteObject(ii.hbmMask.into());
        }
        let (w, h, mut px) = color?;
        if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            // Legacy icon without alpha: opaque wherever the AND mask is black.
            let (_, _, m) = mask?;
            for (p, m) in px
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(m.as_chunks::<4>().0)
            {
                p[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
        Some(ColorImage::from_rgba_unmultiplied([w, h], &px))
    }

    /// Reads a bitmap as top-down RGBA.
    unsafe fn bitmap_pixels(bmp: HBITMAP) -> Option<(usize, usize, Vec<u8>)> {
        if bmp.is_invalid() {
            return None;
        }
        let mut bm = BITMAP::default();
        let n = unsafe {
            GetObjectW(
                bmp.into(),
                size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut c_void),
            )
        };
        if n == 0 || bm.bmWidth <= 0 || bm.bmHeight == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let lines = unsafe {
            let dc = GetDC(None);
            let lines = GetDIBits(
                dc,
                bmp,
                0,
                h as u32,
                Some(px.as_mut_ptr() as *mut c_void),
                &mut bi,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, dc);
            lines
        };
        if lines == 0 {
            return None;
        }
        for p in px.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        Some((w as usize, h as usize, px))
    }
}
