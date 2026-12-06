//! Identifies filesystems and containers from the first bytes of a partition.

use serde::{Deserialize, Serialize};

/// Bytes to read from the start of a partition so every detector below can run
/// (Btrfs keeps its superblock at 64 KiB; swap headers can end at a 64 KiB page).
pub const PROBE_LEN: usize = 0x11000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsKind {
    Ext2,
    Ext3,
    Ext4,
    Btrfs,
    Xfs,
    F2fs,
    Swap,
    Luks,
    Lvm,
    Ntfs,
    Fat12,
    Fat16,
    Fat32,
    ExFat,
    Refs,
    BitLocker,
    Iso9660,
    Udf,
    HfsPlus,
    Apfs,
    Other(String),
}

impl FsKind {
    pub fn name(&self) -> &str {
        match self {
            FsKind::Ext2 => "ext2",
            FsKind::Ext3 => "ext3",
            FsKind::Ext4 => "ext4",
            FsKind::Btrfs => "Btrfs",
            FsKind::Xfs => "XFS",
            FsKind::F2fs => "F2FS",
            FsKind::Swap => "Linux swap",
            FsKind::Luks => "LUKS (encrypted)",
            FsKind::Lvm => "LVM physical volume",
            FsKind::Ntfs => "NTFS",
            FsKind::Fat12 => "FAT12",
            FsKind::Fat16 => "FAT16",
            FsKind::Fat32 => "FAT32",
            FsKind::ExFat => "exFAT",
            FsKind::Refs => "ReFS",
            FsKind::BitLocker => "BitLocker (locked)",
            FsKind::Iso9660 => "ISO 9660",
            FsKind::Udf => "UDF",
            FsKind::HfsPlus => "HFS+",
            FsKind::Apfs => "APFS",
            FsKind::Other(s) => s,
        }
    }

    /// Maps the filesystem name Windows reports (`GetVolumeInformationW`).
    pub fn from_windows_name(name: &str) -> Option<FsKind> {
        Some(match name.to_ascii_uppercase().as_str() {
            "" | "RAW" => return None,
            "NTFS" => FsKind::Ntfs,
            "FAT" | "FAT16" => FsKind::Fat16,
            "FAT12" => FsKind::Fat12,
            "FAT32" => FsKind::Fat32,
            "EXFAT" => FsKind::ExFat,
            "REFS" => FsKind::Refs,
            "CDFS" => FsKind::Iso9660,
            "UDF" => FsKind::Udf,
            _ => FsKind::Other(name.to_string()),
        })
    }

    /// Filesystems Linux uses that Windows can't open by itself.
    pub fn is_linux(&self) -> bool {
        matches!(
            self,
            FsKind::Ext2
                | FsKind::Ext3
                | FsKind::Ext4
                | FsKind::Btrfs
                | FsKind::Xfs
                | FsKind::F2fs
                | FsKind::Swap
                | FsKind::Luks
                | FsKind::Lvm
        )
    }

    /// Whether `wsl --mount` can attach it as a filesystem (as opposed to swap/containers).
    pub fn mountable_in_wsl(&self) -> bool {
        matches!(
            self,
            FsKind::Ext2 | FsKind::Ext3 | FsKind::Ext4 | FsKind::Btrfs | FsKind::Xfs | FsKind::F2fs
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsInfo {
    pub kind: FsKind,
    pub label: String,
    /// UUID / serial as the owning OS prints it (e.g. what `/etc/fstab` uses).
    pub uuid: String,
}

fn at(b: &[u8], off: usize, len: usize) -> Option<&[u8]> {
    b.get(off..off.checked_add(len)?)
}
fn has(b: &[u8], off: usize, magic: &[u8]) -> bool {
    at(b, off, magic.len()) == Some(magic)
}
fn le16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(at(b, off, 2)?.try_into().ok()?))
}
fn le32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(at(b, off, 4)?.try_into().ok()?))
}
fn le64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(at(b, off, 8)?.try_into().ok()?))
}

/// NUL-terminated (and space-padded) byte string.
fn cstr(b: &[u8], off: usize, len: usize) -> String {
    let raw = at(b, off, len).unwrap_or(&[]);
    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).trim_end().to_string()
}

fn uuid(b: &[u8], off: usize) -> String {
    let Some(u) = at(b, off, 16) else {
        return String::new();
    };
    if u.iter().all(|&c| c == 0) {
        return String::new();
    }
    let h: String = u.iter().map(|c| format!("{c:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn info(kind: FsKind, label: String, uuid: String) -> Option<FsInfo> {
    Some(FsInfo { kind, label, uuid })
}

/// Identifies the filesystem/container whose first bytes are `b` (ideally [`PROBE_LEN`] long;
/// shorter buffers just skip the detectors that need more).
pub fn detect_fs(b: &[u8]) -> Option<FsInfo> {
    if has(b, 0, b"LUKS\xba\xbe") {
        let label = if be16(b, 6) == Some(2) {
            cstr(b, 24, 48)
        } else {
            String::new()
        };
        return info(FsKind::Luks, label, cstr(b, 168, 40));
    }
    for sector in 0..4 {
        let o = sector * 512;
        if has(b, o, b"LABELONE") && has(b, o + 24, b"LVM2 001") {
            return info(FsKind::Lvm, String::new(), cstr(b, o + 32, 32));
        }
    }
    if has(b, 0, b"XFSB") {
        return info(FsKind::Xfs, cstr(b, 108, 12), uuid(b, 32));
    }
    if has(b, 3, b"-FVE-FS-") {
        return info(FsKind::BitLocker, String::new(), String::new());
    }
    if has(b, 3, b"NTFS    ") {
        let serial = le64(b, 0x48)
            .map(|s| format!("{s:016X}"))
            .unwrap_or_default();
        return info(FsKind::Ntfs, String::new(), serial);
    }
    if has(b, 3, b"EXFAT   ") {
        return info(
            FsKind::ExFat,
            String::new(),
            le32(b, 100).map(serial32).unwrap_or_default(),
        );
    }
    if has(b, 0, &[0, 0, 0]) && has(b, 3, b"ReFS") {
        return info(FsKind::Refs, String::new(), String::new());
    }
    if has(b, 510, &[0x55, 0xAA]) {
        if has(b, 82, b"FAT32   ") {
            return info(
                FsKind::Fat32,
                fat_label(b, 71),
                le32(b, 67).map(serial32).unwrap_or_default(),
            );
        }
        let kind = if has(b, 54, b"FAT12   ") {
            Some(FsKind::Fat12)
        } else if has(b, 54, b"FAT16   ") || has(b, 54, b"FAT     ") {
            Some(FsKind::Fat16)
        } else {
            None
        };
        if let Some(kind) = kind {
            return info(
                kind,
                fat_label(b, 43),
                le32(b, 39).map(serial32).unwrap_or_default(),
            );
        }
    }
    if le16(b, 1080) == Some(0xEF53) {
        return ext(b);
    }
    if le32(b, 1024) == Some(0xF2F5_2010) {
        let label = utf16_label(b, 1024 + 0x47C, 512);
        return info(FsKind::F2fs, label, uuid(b, 1024 + 0x6C));
    }
    if has(b, 0x10040, b"_BHRfS_M") {
        return info(FsKind::Btrfs, cstr(b, 0x1012B, 256), uuid(b, 0x10020));
    }
    for page in [4096usize, 8192, 16384, 65536] {
        if has(b, page - 10, b"SWAPSPACE2") || has(b, page - 10, b"SWAP-SPACE") {
            return info(FsKind::Swap, cstr(b, 1024 + 28, 16), uuid(b, 1024 + 12));
        }
    }
    if has(b, 1024, b"H+") || has(b, 1024, b"HX") {
        return info(FsKind::HfsPlus, String::new(), String::new());
    }
    if has(b, 32, b"NXSB") {
        return info(FsKind::Apfs, String::new(), uuid(b, 72));
    }
    if has(b, 0x8001, b"CD001") || has(b, 0x8001, b"BEA01") {
        // Hybrid discs carry both; Windows mounts the UDF view, so prefer it.
        let udf = (0..8).any(|k| {
            let o = 0x8001 + k * 2048;
            has(b, o, b"NSR02") || has(b, o, b"NSR03")
        });
        let label = if has(b, 0x8001, b"CD001") {
            cstr(b, 0x8028, 32)
        } else {
            String::new()
        };
        let kind = if udf { FsKind::Udf } else { FsKind::Iso9660 };
        return info(kind, label, String::new());
    }
    None
}

fn be16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(at(b, off, 2)?.try_into().ok()?))
}

fn serial32(s: u32) -> String {
    format!("{:04X}-{:04X}", s >> 16, s & 0xFFFF)
}

fn fat_label(b: &[u8], off: usize) -> String {
    let l = cstr(b, off, 11);
    if l == "NO NAME" { String::new() } else { l }
}

fn utf16_label(b: &[u8], off: usize, len: usize) -> String {
    let Some(raw) = at(b, off, len) else {
        return String::new();
    };
    let units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn ext(b: &[u8]) -> Option<FsInfo> {
    const SB: usize = 1024;
    let compat = le32(b, SB + 0x5C)?;
    let incompat = le32(b, SB + 0x60)?;
    let ro_compat = le32(b, SB + 0x64)?;
    const HAS_JOURNAL: u32 = 0x4;
    const JOURNAL_DEV: u32 = 0x8;
    // Anything beyond filetype/recover/journal_dev/meta_bg in incompat, or beyond
    // sparse_super/large_file/btree_dir in ro_compat, only exists in ext4.
    const EXT3_INCOMPAT: u32 = 0x2 | 0x4 | 0x8 | 0x10;
    const EXT3_RO_COMPAT: u32 = 0x1 | 0x2 | 0x4;
    let label = cstr(b, SB + 0x78, 16);
    let id = uuid(b, SB + 0x68);
    let kind = if incompat & JOURNAL_DEV != 0 {
        FsKind::Other("ext journal".into())
    } else if incompat & !EXT3_INCOMPAT != 0 || ro_compat & !EXT3_RO_COMPAT != 0 {
        FsKind::Ext4
    } else if compat & HAS_JOURNAL != 0 {
        FsKind::Ext3
    } else {
        FsKind::Ext2
    };
    info(kind, label, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img() -> Vec<u8> {
        vec![0u8; PROBE_LEN]
    }
    fn put(b: &mut [u8], off: usize, bytes: &[u8]) {
        b[off..off + bytes.len()].copy_from_slice(bytes);
    }
    const UUID: [u8; 16] = [
        0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77,
        0x88,
    ];

    fn ext_image(compat: u32, incompat: u32, ro: u32) -> Vec<u8> {
        let mut b = img();
        put(&mut b, 1080, &0xEF53u16.to_le_bytes());
        put(&mut b, 1024 + 0x5C, &compat.to_le_bytes());
        put(&mut b, 1024 + 0x60, &incompat.to_le_bytes());
        put(&mut b, 1024 + 0x64, &ro.to_le_bytes());
        put(&mut b, 1024 + 0x68, &UUID);
        put(&mut b, 1024 + 0x78, b"rootfs\0");
        b
    }

    #[test]
    fn ext_versions() {
        let e2 = detect_fs(&ext_image(0, 0x2, 0x1)).unwrap();
        assert_eq!(e2.kind, FsKind::Ext2);
        assert_eq!(e2.label, "rootfs");
        assert_eq!(e2.uuid, "12345678-9abc-def0-1122-334455667788");
        assert_eq!(
            detect_fs(&ext_image(0x4, 0x2, 0x3)).unwrap().kind,
            FsKind::Ext3
        );
        // Typical mkfs.ext4: extents, 64bit, flex_bg, metadata_csum.
        assert_eq!(
            detect_fs(&ext_image(0x3c, 0x2c2, 0x46b)).unwrap().kind,
            FsKind::Ext4
        );
        assert!(FsKind::Ext4.is_linux() && FsKind::Ext4.mountable_in_wsl());
    }

    #[test]
    fn btrfs_xfs_f2fs() {
        let mut b = img();
        put(&mut b, 0x10040, b"_BHRfS_M");
        put(&mut b, 0x10020, &UUID);
        put(&mut b, 0x1012B, b"data\0");
        let i = detect_fs(&b).unwrap();
        assert_eq!((i.kind, i.label.as_str()), (FsKind::Btrfs, "data"));

        let mut b = img();
        put(&mut b, 0, b"XFSB");
        put(&mut b, 108, b"xfsvol\0");
        assert_eq!(detect_fs(&b).unwrap().label, "xfsvol");

        let mut b = img();
        put(&mut b, 1024, &0xF2F5_2010u32.to_le_bytes());
        put(&mut b, 1024 + 0x47C, &[b'a', 0, b'b', 0]);
        let i = detect_fs(&b).unwrap();
        assert_eq!((i.kind, i.label.as_str()), (FsKind::F2fs, "ab"));
    }

    #[test]
    fn swap_luks_lvm() {
        for page in [4096, 65536] {
            let mut b = img();
            put(&mut b, page - 10, b"SWAPSPACE2");
            put(&mut b, 1024 + 28, b"swap1\0");
            let i = detect_fs(&b).unwrap();
            assert_eq!((i.kind, i.label.as_str()), (FsKind::Swap, "swap1"));
        }
        let mut b = img();
        put(&mut b, 0, b"LUKS\xba\xbe\x00\x02");
        put(&mut b, 24, b"secret\0");
        put(&mut b, 168, b"0f1e2d3c-aaaa-bbbb-cccc-000000000000");
        let i = detect_fs(&b).unwrap();
        assert_eq!(i.kind, FsKind::Luks);
        assert_eq!(i.label, "secret");
        assert!(i.uuid.starts_with("0f1e2d3c"));

        let mut b = img();
        put(&mut b, 512, b"LABELONE");
        put(&mut b, 512 + 24, b"LVM2 001");
        assert_eq!(detect_fs(&b).unwrap().kind, FsKind::Lvm);
    }

    #[test]
    fn windows_filesystems() {
        let mut b = img();
        put(&mut b, 3, b"NTFS    ");
        put(&mut b, 0x48, &0x0123_4567_89AB_CDEFu64.to_le_bytes());
        let i = detect_fs(&b).unwrap();
        assert_eq!(
            (i.kind, i.uuid.as_str()),
            (FsKind::Ntfs, "0123456789ABCDEF")
        );

        let mut b = img();
        put(&mut b, 3, b"EXFAT   ");
        put(&mut b, 100, &0xABCD_1234u32.to_le_bytes());
        assert_eq!(detect_fs(&b).unwrap().uuid, "ABCD-1234");

        let mut b = img();
        put(&mut b, 510, &[0x55, 0xAA]);
        put(&mut b, 82, b"FAT32   ");
        put(&mut b, 71, b"USBSTICK   ");
        let i = detect_fs(&b).unwrap();
        assert_eq!((i.kind, i.label.as_str()), (FsKind::Fat32, "USBSTICK"));

        let mut b = img();
        put(&mut b, 510, &[0x55, 0xAA]);
        put(&mut b, 54, b"FAT16   ");
        put(&mut b, 43, b"NO NAME    ");
        let i = detect_fs(&b).unwrap();
        assert_eq!((i.kind, i.label.as_str()), (FsKind::Fat16, ""));

        let mut b = img();
        put(&mut b, 3, b"-FVE-FS-");
        assert_eq!(detect_fs(&b).unwrap().kind, FsKind::BitLocker);

        let mut b = img();
        put(&mut b, 3, b"ReFS");
        assert_eq!(detect_fs(&b).unwrap().kind, FsKind::Refs);
    }

    #[test]
    fn optical_and_unknown() {
        let mut b = img();
        put(&mut b, 0x8001, b"CD001");
        put(&mut b, 0x8028, b"UBUNTU_24_04                    ");
        let i = detect_fs(&b).unwrap();
        assert_eq!(
            (i.kind, i.label.as_str()),
            (FsKind::Iso9660, "UBUNTU_24_04")
        );
        put(&mut b, 0x8801, b"NSR02");
        assert_eq!(detect_fs(&b).unwrap().kind, FsKind::Udf);

        assert_eq!(detect_fs(&img()), None);
        // An MBR (boot signature, no FAT header) isn't a filesystem.
        let mut b = img();
        put(&mut b, 510, &[0x55, 0xAA]);
        assert_eq!(detect_fs(&b), None);
        // Truncated buffers don't panic.
        assert_eq!(detect_fs(&[0u8; 10]), None);
    }

    #[test]
    fn windows_names() {
        assert_eq!(FsKind::from_windows_name("NTFS"), Some(FsKind::Ntfs));
        assert_eq!(FsKind::from_windows_name("exFAT"), Some(FsKind::ExFat));
        assert_eq!(FsKind::from_windows_name(""), None);
        assert!(!FsKind::Ntfs.is_linux());
    }
}
