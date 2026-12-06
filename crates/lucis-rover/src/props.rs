//! Facts for the Properties window that Explorer hides or spreads over several tabs: real size vs
//! size on disk, hard-link count, link targets, alternate data streams, attribute flags, owner
//! and the programs that have a file open. Gathered on a worker thread.

use lucis_rover_ops::{osfs, platform::Platform, step::LinkKind};
use std::{
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HLOCAL, LocalFree},
        Security::{
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
            LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            SID_NAME_USE,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_STANDARD_INFO, FileStandardInfo, FindClose, FindFirstFileW, FindFirstStreamW,
            FindNextStreamW, FindStreamInfoStandard, GetCompressedFileSizeW, GetDiskFreeSpaceW,
            GetFileInformationByHandle, GetFileInformationByHandleEx, OPEN_EXISTING,
            WIN32_FIND_DATAW, WIN32_FIND_STREAM_DATA,
        },
    },
    core::{PCWSTR, PWSTR},
};

pub const READONLY: u32 = 0x1;
pub const HIDDEN: u32 = 0x2;
const SYSTEM: u32 = 0x4;
const ARCHIVE: u32 = 0x20;
const SPARSE: u32 = 0x200;
const REPARSE: u32 = 0x400;
const COMPRESSED: u32 = 0x800;
const OFFLINE: u32 = 0x1000;
const NOT_INDEXED: u32 = 0x2000;
const ENCRYPTED: u32 = 0x4000;
const INTEGRITY: u32 = 0x8000;
const RECALL_ON_OPEN: u32 = 0x4_0000;
const PINNED: u32 = 0x8_0000;
const UNPINNED: u32 = 0x10_0000;
const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

/// Attribute flags worth showing, with a short explanation.
pub const FLAGS: &[(u32, &str, &str)] = &[
    (ARCHIVE, "Archive", "Changed since the last backup"),
    (SYSTEM, "System", "Used by Windows"),
    (
        COMPRESSED,
        "Compressed",
        "NTFS compression saves space on disk",
    ),
    (ENCRYPTED, "Encrypted", "EFS: only your account can read it"),
    (SPARSE, "Sparse", "Unwritten ranges take no disk space"),
    (OFFLINE, "Offline", "The data isn't on this computer"),
    (
        NOT_INDEXED,
        "Not indexed",
        "Windows Search skips its contents",
    ),
    (
        INTEGRITY,
        "Integrity",
        "ReFS checks its data for corruption",
    ),
    (
        PINNED,
        "Always keep on this device",
        "Cloud file kept downloaded",
    ),
    (UNPINNED, "Online-only", "Cloud file downloaded when opened"),
    (
        RECALL_ON_OPEN,
        "Online-only",
        "Cloud item fetched when opened",
    ),
    (
        RECALL_ON_DATA_ACCESS,
        "Online-only",
        "Cloud file downloaded when read",
    ),
];

/// One file or folder.
#[derive(Clone, Default)]
pub struct Item {
    pub is_dir: bool,
    pub size: u64,
    /// Bytes allocated on disk (compression, sparse ranges and small files resident in the MFT
    /// make it differ from `size`).
    pub on_disk: Option<u64>,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub attrs: u32,
    pub links: Option<u32>,
    pub file_id: Option<String>,
    /// What kind of reparse point it is, and where a link points.
    pub reparse: Option<(String, Option<PathBuf>)>,
    /// Alternate data streams: name and size.
    pub streams: Vec<(String, u64)>,
    pub owner: Option<String>,
    pub holders: Vec<String>,
    /// Mode bits, owner and so on for files inside WSL (`\\wsl.localhost\…`).
    pub linux: Option<Result<crate::wsl::LinuxMeta, String>>,
}

/// Running totals for folders and multiple items.
#[derive(Clone, Default)]
pub struct Totals {
    pub files: u64,
    pub folders: u64,
    pub size: u64,
    pub on_disk: u64,
    pub unreadable: u64,
    pub done: bool,
}

#[derive(Default)]
pub struct State {
    pub item: Option<Item>,
    pub totals: Totals,
}

/// Gathers everything for `paths` in the background; `state` fills in as results arrive.
pub struct Gather {
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Gather {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Gather {
    pub fn start(paths: Vec<PathBuf>, repaint: impl Fn() + Send + 'static) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            if let [one] = paths.as_slice() {
                let item = item(one);
                st.lock().unwrap().item = Some(item);
                repaint();
            }
            let mut last = std::time::Instant::now();
            let mut t = Totals::default();
            for p in &paths {
                walk(p, &mut t, &sp, &mut |t| {
                    if last.elapsed().as_millis() > 150 {
                        last = std::time::Instant::now();
                        st.lock().unwrap().totals = t.clone();
                        repaint();
                    }
                });
                if sp.load(Ordering::Relaxed) {
                    return;
                }
            }
            t.done = true;
            st.lock().unwrap().totals = t;
            repaint();
        });
        Self { state, stop }
    }
}

fn wide(p: &Path) -> Vec<u16> {
    lucis_rover_core::path::os_path(p)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect()
}

/// Everything about one item (not following links).
pub fn item(path: &Path) -> Item {
    let mut it = Item::default();
    let Ok(md) = osfs::symlink_metadata(path) else {
        return it;
    };
    it.is_dir = md.is_dir() || lucis_rover_ops::platform::is_dir_link(&md);
    it.size = if md.is_dir() { 0 } else { md.len() };
    it.created = md.created().ok();
    it.modified = md.modified().ok();
    it.accessed = md.accessed().ok();
    it.attrs = md.file_attributes();
    let w = wide(path);
    unsafe {
        if let Ok(h) = CreateFileW(
            PCWSTR(w.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        ) {
            let mut std_info = FILE_STANDARD_INFO::default();
            if GetFileInformationByHandleEx(
                h,
                FileStandardInfo,
                (&raw mut std_info).cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            )
            .is_ok()
            {
                it.links = Some(std_info.NumberOfLinks);
                if !it.is_dir {
                    it.on_disk = Some(std_info.AllocationSize.max(0) as u64);
                }
            }
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            if GetFileInformationByHandle(h, &mut info).is_ok() {
                let id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
                it.file_id = Some(format!(
                    "{id:#018x} on volume {:08X}",
                    info.dwVolumeSerialNumber
                ));
            }
            let _ = CloseHandle(h);
        }
    }
    if it.attrs & REPARSE != 0 {
        it.reparse = Some(reparse(path));
    }
    if let Some((distro, p)) = crate::wsl::linux_location(path) {
        it.linux = Some(crate::wsl::linux_meta(&distro, &p));
        return it;
    }
    it.streams = streams(path);
    it.owner = owner(path);
    if !it.is_dir {
        it.holders = crate::winops::WinPlatform.lock_holders(path);
    }
    it
}

fn reparse(path: &Path) -> (String, Option<PathBuf>) {
    let target = osfs::read_link(path).ok().map(osfs::plain);
    match crate::winops::WinPlatform.link_kind(path) {
        Some(LinkKind::Symbolic) => return ("Symbolic link".to_owned(), target),
        Some(LinkKind::Junction) => return ("Junction".to_owned(), target),
        _ => {}
    }
    let mut data = WIN32_FIND_DATAW::default();
    let w = wide(path);
    let tag = unsafe { FindFirstFileW(PCWSTR(w.as_ptr()), &mut data) }
        .map(|h| {
            unsafe {
                let _ = FindClose(h);
            }
            data.dwReserved0
        })
        .unwrap_or(0);
    let kind = match tag {
        t if t & 0xFFFF_0FFF == 0x9000_001A => {
            "Cloud file (OneDrive or another sync app)".to_owned()
        }
        0x8000_0013 => "Deduplicated (Data Deduplication)".to_owned(),
        0x8000_0017 => "Compressed by Windows (CompactOS/WOF)".to_owned(),
        0x8000_001B => "App execution alias".to_owned(),
        0x8000_0023 => "Unix socket".to_owned(),
        0x8000_0024..=0x8000_0027 => "WSL special file".to_owned(),
        0 => "Reparse point".to_owned(),
        t => format!("Reparse point (tag {t:#010X})"),
    };
    (kind, None)
}

/// Alternate data streams (not the file's main contents).
pub fn streams(path: &Path) -> Vec<(String, u64)> {
    let w = wide(path);
    let mut out = Vec::new();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let Ok(h) = (unsafe {
        FindFirstStreamW(
            PCWSTR(w.as_ptr()),
            FindStreamInfoStandard,
            (&raw mut data).cast(),
            None,
        )
    }) else {
        return out;
    };
    loop {
        let name = String::from_utf16_lossy(
            &data.cStreamName[..data
                .cStreamName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cStreamName.len())],
        );
        // ":Zone.Identifier:$DATA" → "Zone.Identifier"; "::$DATA" is the main stream.
        let name = name.trim_end_matches(":$DATA").trim_start_matches(':');
        if !name.is_empty() {
            out.push((name.to_owned(), data.StreamSize.max(0) as u64));
        }
        if unsafe { FindNextStreamW(h, (&raw mut data).cast()) }.is_err() {
            break;
        }
    }
    unsafe {
        let _ = FindClose(h);
    }
    out
}

fn owner(path: &Path) -> Option<String> {
    let w = wide(path);
    let mut sid = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let r = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            &mut sd,
        )
    };
    if r.0 != 0 {
        return None;
    }
    let mut name = [0u16; 256];
    let mut domain = [0u16; 256];
    let (mut n, mut d) = (name.len() as u32, domain.len() as u32);
    let mut use_ = SID_NAME_USE::default();
    let ok = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut n,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut d,
            &mut use_,
        )
    }
    .is_ok();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    ok.then(|| {
        let name = String::from_utf16_lossy(&name[..n as usize]);
        let domain = String::from_utf16_lossy(&domain[..d as usize]);
        if domain.is_empty() {
            name
        } else {
            format!("{domain}\\{name}")
        }
    })
}

/// Bytes per cluster on the volume holding `path`.
fn cluster(path: &Path) -> u64 {
    let Some(root) = crate::winops::volume_root(path) else {
        return 4096;
    };
    let w: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    let (mut spc, mut bps, mut free, mut total) = (0u32, 0u32, 0u32, 0u32);
    let ok = unsafe {
        GetDiskFreeSpaceW(
            PCWSTR(w.as_ptr()),
            Some(&mut spc),
            Some(&mut bps),
            Some(&mut free),
            Some(&mut total),
        )
    }
    .is_ok();
    if ok && spc > 0 && bps > 0 {
        u64::from(spc) * u64::from(bps)
    } else {
        4096
    }
}

/// Size on disk for one file found while walking: compressed and sparse files ask the file
/// system; others round up to whole clusters (as Explorer does).
fn on_disk(path: &Path, size: u64, attrs: u32, cluster: u64) -> u64 {
    let size = if attrs & (COMPRESSED | SPARSE) != 0 {
        let w = wide(path);
        let mut high = 0u32;
        let low = unsafe { GetCompressedFileSizeW(PCWSTR(w.as_ptr()), Some(&mut high)) };
        if low == u32::MAX {
            size
        } else {
            (u64::from(high) << 32) | u64::from(low)
        }
    } else if attrs & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0 {
        0
    } else {
        size
    };
    size.div_ceil(cluster) * cluster
}

/// Adds `path` (and everything below it, not following links) to `t`.
fn walk(path: &Path, t: &mut Totals, stop: &AtomicBool, tick: &mut dyn FnMut(&Totals)) {
    let cluster = cluster(path);
    let Ok(md) = osfs::symlink_metadata(path) else {
        t.unreadable += 1;
        return;
    };
    if !md.is_dir() || md.file_type().is_symlink() {
        if md.is_dir() {
            t.folders += 1;
        } else {
            t.files += 1;
            t.size += md.len();
            t.on_disk += on_disk(path, md.len(), md.file_attributes(), cluster);
        }
        return;
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(rd) = osfs::read_dir(&dir) else {
            t.unreadable += 1;
            continue;
        };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else {
                t.unreadable += 1;
                continue;
            };
            if m.is_dir() {
                t.folders += 1;
                if !m.file_type().is_symlink() {
                    stack.push(e.path());
                }
            } else {
                t.files += 1;
                t.size += m.len();
                t.on_disk += on_disk(&e.path(), m.len(), m.file_attributes(), cluster);
            }
        }
        tick(t);
    }
}

/// Sets or clears read-only / hidden.
pub fn set_attr(path: &Path, flag: u32, on: bool) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW};
    let attrs = osfs::symlink_metadata(path)?.file_attributes();
    let new = if on { attrs | flag } else { attrs & !flag };
    let w = wide(path);
    unsafe { SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(new)) }
        .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
}

/// Removes the "came from the internet" mark (the `Zone.Identifier` stream).
pub fn unblock(path: &Path) -> std::io::Result<()> {
    let mut s = path.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    osfs::remove_file(Path::new(&s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_links_streams_and_sizes() {
        let dir = std::env::temp_dir().join(format!("mp-props-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        fs::write(&file, vec![b'x'; 10_000]).unwrap();
        fs::hard_link(&file, dir.join("b.txt")).unwrap();
        let mut zone = file.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        fs::write(&zone, "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();

        let it = item(&file);
        assert_eq!(it.size, 10_000);
        assert_eq!(it.links, Some(2));
        assert!(it.on_disk.is_some_and(|d| d >= 10_000));
        assert_eq!(it.streams, vec![("Zone.Identifier".to_owned(), 26)]);
        assert!(it.owner.is_some());
        unblock(&file).unwrap();
        assert!(streams(&file).is_empty());

        set_attr(&file, READONLY, true).unwrap();
        assert!(item(&file).attrs & READONLY != 0);
        set_attr(&file, READONLY, false).unwrap();

        let mut t = Totals::default();
        walk(&dir, &mut t, &AtomicBool::new(false), &mut |_| {});
        assert_eq!((t.files, t.folders, t.size), (2, 0, 20_000));
        assert!(t.on_disk >= 20_000);
        fs::remove_dir_all(&dir).unwrap();
    }
}
