use std::io::{self, Read, Seek, SeekFrom};

const MAX_READ: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const DIRECTORY: u32 = 0x8000_0000;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn word(bytes: &[u8], offset: usize) -> io::Result<u16> {
    bytes
        .get(offset..)
        .and_then(|bytes| bytes.first_chunk::<2>())
        .map(|value| u16::from_le_bytes(*value))
        .ok_or_else(|| invalid("The PE version structure is truncated."))
}

fn dword(bytes: &[u8], offset: usize) -> io::Result<u32> {
    bytes
        .get(offset..)
        .and_then(|bytes| bytes.first_chunk::<4>())
        .map(|value| u32::from_le_bytes(*value))
        .ok_or_else(|| invalid("The PE version structure is truncated."))
}

fn read_at(
    input: &mut (impl Read + Seek),
    length: u64,
    offset: u64,
    count: usize,
) -> io::Result<Vec<u8>> {
    if count > MAX_READ
        || offset
            .checked_add(count as u64)
            .is_none_or(|end| end > length)
    {
        return Err(invalid(
            "The PE version range is truncated or exceeds its inspection budget.",
        ));
    }
    input.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; count];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

struct Section {
    rva: u32,
    raw: u32,
    length: u32,
}

struct Image<'a, R> {
    input: &'a mut R,
    length: u64,
    headers: u32,
    sections: Vec<Section>,
    resource_rva: u32,
    resource_length: u32,
}

#[derive(Clone, Copy)]
struct Entry {
    name: u32,
    target: u32,
}

impl<R: Read + Seek> Image<'_, R> {
    fn read_rva(&mut self, rva: u32, count: usize) -> io::Result<Vec<u8>> {
        let end = u64::from(rva) + count as u64;
        let mut offset = (end <= u64::from(self.headers)).then_some(u64::from(rva));
        for section in &self.sections {
            if rva >= section.rva && end <= u64::from(section.rva) + u64::from(section.length) {
                let candidate = u64::from(section.raw) + u64::from(rva - section.rva);
                if offset.replace(candidate).is_some() {
                    return Err(invalid(
                        "The PE version range maps to overlapping sections.",
                    ));
                }
            }
        }
        let offset =
            offset.ok_or_else(|| invalid("The PE version range has no file-backed section."))?;
        read_at(self.input, self.length, offset, count)
    }

    fn resource_at(&mut self, offset: u32, count: usize) -> io::Result<Vec<u8>> {
        if u64::from(offset) + count as u64 > u64::from(self.resource_length) {
            return Err(invalid(
                "The version directory escapes the declared resource range.",
            ));
        }
        let rva = self
            .resource_rva
            .checked_add(offset)
            .ok_or_else(|| invalid("The version directory address overflows."))?;
        self.read_rva(rva, count)
    }

    fn directory(&mut self, offset: u32) -> io::Result<Vec<Entry>> {
        let header = self.resource_at(offset, 16)?;
        let count = usize::from(word(&header, 12)?) + usize::from(word(&header, 14)?);
        if count > MAX_ENTRIES {
            return Err(invalid(
                "The version directory exceeds its 4096-entry inspection budget.",
            ));
        }
        let start = offset
            .checked_add(16)
            .ok_or_else(|| invalid("The version directory address overflows."))?;
        self.resource_at(start, count * 8)?
            .as_chunks::<8>()
            .0
            .iter()
            .map(|entry| {
                Ok(Entry {
                    name: dword(entry, 0)?,
                    target: dword(entry, 4)?,
                })
            })
            .collect()
    }
}

fn child(entries: &[Entry], id: u32) -> io::Result<Option<u32>> {
    let mut matches = entries.iter().filter(|entry| entry.name == id);
    let Some(entry) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() || entry.target & DIRECTORY == 0 {
        return Err(invalid(
            "The version resource has an ambiguous or invalid directory entry.",
        ));
    }
    Ok(Some(entry.target & !DIRECTORY))
}

pub(super) fn version(input: &mut (impl Read + Seek), length: u64) -> io::Result<Option<String>> {
    let dos = read_at(input, length, 0, 64)?;
    if dos.get(..2) != Some(b"MZ") {
        return Err(invalid("The selected file is not a PE image."));
    }
    let pe_offset = u64::from(dword(&dos, 60)?);
    let pe = read_at(input, length, pe_offset, 24)?;
    if pe.get(..4) != Some(b"PE\0\0") {
        return Err(invalid("The selected file has no valid PE signature."));
    }
    let count = usize::from(word(&pe, 6)?);
    if count > 96 {
        return Err(invalid("The PE image exceeds Windows' 96-section limit."));
    }
    let optional_length = usize::from(word(&pe, 20)?);
    let optional = read_at(input, length, pe_offset + 24, optional_length)?;
    let directory_offset = match word(&optional, 0)? {
        0x10B => 96,
        0x20B => 112,
        _ => return Err(invalid("The PE optional-header format is unsupported.")),
    };
    if dword(&optional, directory_offset - 4)? < 3 {
        return Ok(None);
    }
    let resource_rva = dword(&optional, directory_offset + 16)?;
    let resource_length = dword(&optional, directory_offset + 20)?;
    if resource_rva == 0 || resource_length == 0 {
        return Ok(None);
    }
    let table = read_at(
        input,
        length,
        pe_offset + 24 + optional_length as u64,
        count * 40,
    )?;
    let sections = table
        .as_chunks::<40>()
        .0
        .iter()
        .map(|section| {
            Ok(Section {
                rva: dword(section, 12)?,
                raw: dword(section, 20)?,
                length: dword(section, 16)?,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let mut image = Image {
        input,
        length,
        sections,
        resource_rva,
        resource_length,
        headers: dword(&optional, 60)?,
    };
    let Some(types) = child(&image.directory(0)?, 16)? else {
        return Ok(None);
    };
    let Some(names) = child(&image.directory(types)?, 1)? else {
        return Ok(None);
    };
    let languages = image.directory(names)?;
    let leaf = languages
        .iter()
        .find(|entry| entry.name == 0)
        .or_else(|| languages.iter().find(|entry| entry.name & DIRECTORY == 0))
        .ok_or_else(|| invalid("The version resource has no numeric language entry."))?;
    if leaf.target & DIRECTORY != 0 {
        return Err(invalid(
            "The version resource language is not a data entry.",
        ));
    }
    let data = image.resource_at(leaf.target, 16)?;
    let size = dword(&data, 4)? as usize;
    fixed_version(&image.read_rva(dword(&data, 0)?, size)?)
}

fn fixed_version(bytes: &[u8]) -> io::Result<Option<String>> {
    let length = usize::from(word(bytes, 0)?);
    let root = bytes
        .get(..length)
        .filter(|root| root.len() >= 6)
        .ok_or_else(|| invalid("The fixed version block is truncated."))?;
    if word(root, 4)? != 0 {
        return Err(invalid("The fixed version block is not binary."));
    }
    let mut offset = 6;
    for unit in "VS_VERSION_INFO".encode_utf16().chain([0]) {
        if word(root, offset)? != unit {
            return Err(invalid("The fixed version block key is invalid."));
        }
        offset += 2;
    }
    let size = usize::from(word(root, 2)?);
    if size == 0 {
        return Ok(None);
    }
    offset = (offset + 3) & !3;
    let value = root
        .get(offset..offset + size)
        .filter(|value| value.len() >= 52)
        .ok_or_else(|| invalid("The fixed version value is truncated."))?;
    if dword(value, 0)? != 0xFEEF_04BD {
        return Err(invalid("The fixed version signature is invalid."));
    }
    let (ms, ls) = (dword(value, 8)?, dword(value, 12)?);
    Ok(Some(format!(
        "{}.{}.{}.{}",
        ms >> 16,
        ms & 0xFFFF,
        ls >> 16,
        ls & 0xFFFF
    )))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn put_word(bytes: &mut [u8], offset: usize, value: u16) {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_dword(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn fixture(pe64: bool) -> Vec<u8> {
        let mut bytes = vec![0; 0x600];
        bytes[..2].copy_from_slice(b"MZ");
        put_dword(&mut bytes, 60, 0x80);
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        put_word(&mut bytes, 0x86, 1);
        let optional_length = if pe64 { 240 } else { 224 };
        put_word(&mut bytes, 0x94, optional_length);
        put_word(&mut bytes, 0x98, if pe64 { 0x20B } else { 0x10B });
        put_dword(&mut bytes, 0x98 + 60, 0x200);
        let directory = 0x98 + if pe64 { 112 } else { 96 };
        put_dword(&mut bytes, directory - 4, 3);
        put_dword(&mut bytes, directory + 16, 0x1000);
        put_dword(&mut bytes, directory + 20, 0x300);
        let section = 0x98 + usize::from(optional_length);
        put_dword(&mut bytes, section + 12, 0x1000);
        put_dword(&mut bytes, section + 16, 0x400);
        put_dword(&mut bytes, section + 20, 0x200);
        for (offset, id, target) in [
            (0x200, 16, DIRECTORY | 0x20),
            (0x220, 1, DIRECTORY | 0x40),
            (0x240, 0x409, 0x60),
        ] {
            put_word(&mut bytes, offset + 14, 1);
            put_dword(&mut bytes, offset + 16, id);
            put_dword(&mut bytes, offset + 20, target);
        }
        put_dword(&mut bytes, 0x260, 0x1080);
        put_dword(&mut bytes, 0x264, 92);
        put_word(&mut bytes, 0x280, 92);
        put_word(&mut bytes, 0x282, 52);
        for (index, unit) in "VS_VERSION_INFO".encode_utf16().chain([0]).enumerate() {
            put_word(&mut bytes, 0x286 + index * 2, unit);
        }
        put_dword(&mut bytes, 0x2A8, 0xFEEF_04BD);
        put_dword(&mut bytes, 0x2B0, 0x0001_0002);
        put_dword(&mut bytes, 0x2B4, 0x0003_0004);
        bytes
    }

    fn read(bytes: Vec<u8>) -> io::Result<Option<String>> {
        let length = bytes.len() as u64;
        version(&mut Cursor::new(bytes), length)
    }

    #[test]
    fn pe32_and_pe64_read_the_resource_not_the_whole_image_or_a_display_alias() {
        for pe64 in [false, true] {
            assert_eq!(read(fixture(pe64)).unwrap().as_deref(), Some("1.2.3.4"));
            let mut absent = fixture(pe64);
            let directory = 0x98 + if pe64 { 112 } else { 96 };
            put_dword(&mut absent, directory + 16, 0);
            assert_eq!(read(absent).unwrap(), None);
        }
    }

    #[test]
    fn malformed_or_oversized_version_ranges_are_errors_not_empty_success() {
        for (offset, value) in [
            (0x264, MAX_READ as u32 + 1),
            (0x260, 0xFFFF_FFFF),
            (0x20C, 4097 << 16),
            (0x280, 0x0034_FFFF),
        ] {
            let mut bytes = fixture(true);
            put_dword(&mut bytes, offset, value);
            assert_eq!(read(bytes).unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }
}
