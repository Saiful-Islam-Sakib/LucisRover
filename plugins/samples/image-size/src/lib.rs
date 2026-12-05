//! Sample plugin: a "Dimensions" column for images, read from the file header only.

use std::alloc::{Layout, alloc as raw_alloc};

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: i32) -> i32 {
    let len = (len.max(1)) as usize;
    // Never freed: the host makes a new instance for every call.
    unsafe { raw_alloc(Layout::from_size_align(len, 8).unwrap()) as i32 }
}

fn slice<'a>(ptr: i32, len: i32) -> &'a [u8] {
    unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) }
}

fn out(s: String) -> i64 {
    let b = s.into_bytes().leak();
    ((b.as_ptr() as i64) << 32) | b.len() as i64
}

#[unsafe(no_mangle)]
pub extern "C" fn column(_ip: i32, _il: i32, _np: i32, _nl: i32, dp: i32, dl: i32) -> i64 {
    match size(slice(dp, dl)) {
        Some((w, h)) => out(format!("{w} × {h}")),
        None => out(String::new()),
    }
}

fn be16(d: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_be_bytes(d.get(i..i + 2)?.try_into().ok()?) as u32)
}
fn le16(d: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?) as u32)
}
fn be32(d: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?))
}
fn le32(d: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?))
}
fn le24(d: &[u8], i: usize) -> Option<u32> {
    let b = d.get(i..i + 3)?;
    Some(b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16)
}

pub fn size(d: &[u8]) -> Option<(u32, u32)> {
    if d.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be32(d, 16)?, be32(d, 20)?));
    }
    if d.starts_with(b"GIF8") {
        return Some((le16(d, 6)?, le16(d, 8)?));
    }
    if d.starts_with(b"BM") {
        let h = le32(d, 22)? as i32;
        return Some((le32(d, 18)?, h.unsigned_abs()));
    }
    if d.starts_with(&[0, 0, 1, 0]) {
        let w = *d.get(6)? as u32;
        let h = *d.get(7)? as u32;
        return Some((if w == 0 { 256 } else { w }, if h == 0 { 256 } else { h }));
    }
    if d.starts_with(b"RIFF") && d.get(8..12)? == b"WEBP" {
        return match d.get(12..16)? {
            b"VP8 " => Some((le16(d, 26)? & 0x3fff, le16(d, 28)? & 0x3fff)),
            b"VP8L" => {
                let b = le32(d, 21)?;
                Some(((b & 0x3fff) + 1, ((b >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some((le24(d, 24)? + 1, le24(d, 27)? + 1)),
            _ => None,
        };
    }
    if d.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < d.len() {
            if d[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = d[i + 1];
            if m == 0xFF {
                i += 1;
                continue;
            }
            let sof = matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC);
            if sof {
                return Some((be16(d, i + 7)?, be16(d, i + 5)?));
            }
            if matches!(m, 0xD0..=0xD9 | 0x01) {
                i += 2;
                continue;
            }
            i += 2 + be16(d, i + 2)? as usize;
        }
    }
    None
}
