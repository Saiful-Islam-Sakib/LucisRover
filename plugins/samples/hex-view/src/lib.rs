//! Sample plugin: a hex-dump preview for binaries, with basic PE (exe/dll) facts.

use std::alloc::{Layout, alloc as raw_alloc};
use std::fmt::Write;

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

fn json(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[unsafe(no_mangle)]
pub extern "C" fn preview(np: i32, nl: i32, dp: i32, dl: i32) -> i64 {
    let name = String::from_utf8_lossy(slice(np, nl)).into_owned();
    let data = slice(dp, dl);
    let mut table = vec![("Bytes shown".to_owned(), data.len().to_string())];
    table.extend(pe_info(data));
    let rows: Vec<String> = table
        .iter()
        .map(|(k, v)| format!("[{},{}]", json(k), json(v)))
        .collect();
    out(format!(
        "{{\"title\":{},\"text\":{},\"mono\":true,\"table\":[{}]}}",
        json(&name),
        json(&dump(&data[..data.len().min(4096)])),
        rows.join(",")
    ))
}

pub fn dump(d: &[u8]) -> String {
    let mut s = String::new();
    for (n, row) in d.chunks(16).enumerate() {
        let _ = write!(s, "{:08X}  ", n * 16);
        for i in 0..16 {
            match row.get(i) {
                Some(b) => {
                    let _ = write!(s, "{b:02X} ");
                }
                None => s.push_str("   "),
            }
            if i == 7 {
                s.push(' ');
            }
        }
        s.push(' ');
        s.extend(row.iter().map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            }
        }));
        s.push('\n');
    }
    s
}

fn le16(d: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?))
}
fn le32(d: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?))
}

pub fn pe_info(d: &[u8]) -> Vec<(String, String)> {
    let mut t = Vec::new();
    if !d.starts_with(b"MZ") {
        return t;
    }
    let Some(pe) = le32(d, 0x3c).map(|v| v as usize) else {
        return t;
    };
    if d.get(pe..pe + 4) != Some(b"PE\0\0") {
        t.push(("Format".into(), "MS-DOS executable".into()));
        return t;
    }
    let (Some(machine), Some(sections), Some(flags), Some(magic)) = (
        le16(d, pe + 4),
        le16(d, pe + 6),
        le16(d, pe + 22),
        le16(d, pe + 24),
    ) else {
        return t;
    };
    let kind = if flags & 0x2000 != 0 { "DLL" } else { "Program" };
    let bits = if magic == 0x20b { "64-bit" } else { "32-bit" };
    t.push(("Format".into(), format!("PE {kind} ({bits})")));
    let arch = match machine {
        0x14c => "x86",
        0x8664 => "x64",
        0xaa64 => "ARM64",
        0x1c4 => "ARM",
        _ => "other",
    };
    t.push(("Machine".into(), arch.into()));
    t.push(("Sections".into(), sections.to_string()));
    if let Some(sub) = le16(d, pe + 24 + 68) {
        let s = match sub {
            1 => "Native",
            2 => "Windows GUI",
            3 => "Console",
            10..=13 => "EFI",
            _ => "other",
        };
        t.push(("Subsystem".into(), s.into()));
    }
    t
}
