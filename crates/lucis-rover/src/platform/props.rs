//! Facts for the Properties window that Explorer hides or spreads over several tabs: real size vs
//! size on disk, hard-link count, link targets, alternate data streams, attribute flags, owner
//! and the programs that have a file open. Collected by caller-owned workers.

use lucis_rover_ops::{osfs, platform::Platform, step::LinkKind};
use std::{
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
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

use crate::platform::wstr::wide_path as wide;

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
const MAX_ERRORS: usize = 12;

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
    pub reparse: Option<Reparse>,
    /// Alternate data streams: name and size.
    pub streams: Vec<(String, u64)>,
    pub owner: Option<String>,
    pub holders: Vec<String>,
    pub holder_error: Option<String>,
    /// Mode bits, owner and so on for files inside WSL (`\\wsl.localhost\…`).
    pub linux: Option<Result<crate::wsl::LinuxMeta, String>>,
}

#[derive(Clone)]
pub struct Reparse {
    pub kind: String,
    pub target: Option<LinkTarget>,
}

#[derive(Clone)]
pub struct LinkTarget {
    pub path: PathBuf,
    pub resolved: PathBuf,
    pub state: TargetState,
}

#[derive(Clone)]
pub enum TargetState {
    Directory,
    File,
    Missing,
    Unavailable(String),
}

/// Running totals for folders and multiple items.
#[derive(Clone, Default)]
pub struct Totals {
    pub files: u64,
    pub folders: u64,
    pub size: u64,
    pub on_disk: u64,
    pub unreadable: u64,
    pub errors: Vec<String>,
    pub done: bool,
}

#[derive(Clone, Default)]
pub struct State {
    pub item: Option<Item>,
    pub totals: Totals,
}

/// Publishes nonterminal progress; the returned snapshot is the terminal outcome.
pub fn gather(paths: &[PathBuf], stop: &AtomicBool, mut publish: impl FnMut(&State)) -> State {
    let mut state = State::default();
    if stop.load(Ordering::Relaxed) {
        return state;
    }
    if let [one] = paths {
        match item(one, stop) {
            Ok(item) => {
                if let Some(error) = &item.holder_error {
                    record_diagnostic(&mut state.totals, one, error);
                }
                state.item = Some(item);
            }
            Err(error) => {
                record_error(&mut state.totals, one, error);
                state.totals.done = true;
                return state;
            }
        }
        if stop.load(Ordering::Relaxed) {
            return state;
        }
        publish(&state);
    }
    let mut last = std::time::Instant::now();
    let mut totals = Totals {
        errors: state.totals.errors.clone(),
        ..Default::default()
    };
    for path in paths {
        if stop.load(Ordering::Relaxed) {
            state.totals = totals;
            return state;
        }
        walk(path, &mut totals, stop, &mut |totals| {
            if last.elapsed().as_millis() > 150 {
                last = std::time::Instant::now();
                state.totals = totals.clone();
                publish(&state);
            }
        });
        if stop.load(Ordering::Relaxed) {
            state.totals = totals;
            return state;
        }
    }
    totals.done = true;
    state.totals = totals;
    state
}

/// Everything about one item (not following links).
pub fn item(path: &Path, stop: &AtomicBool) -> std::io::Result<Item> {
    let mut it = Item::default();
    let md = osfs::symlink_metadata(path)?;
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
        it.linux = Some(crate::wsl::linux_meta(&distro, &p, stop));
        return Ok(it);
    }
    it.streams = streams(path);
    it.owner = owner(path);
    if !it.is_dir {
        match crate::winops::WinPlatform.lock_holders(path) {
            Ok(holders) => it.holders = holders,
            Err(error) => it.holder_error = Some(format!("Lock-holder lookup failed: {error}")),
        }
    }
    Ok(it)
}

fn link_target(link: &Path, path: PathBuf) -> LinkTarget {
    let resolved = if path.is_absolute() {
        path.clone()
    } else {
        lucis_rover_core::path::normalize(&osfs::plain(
            link.parent().unwrap_or(Path::new("")).join(&path),
        ))
    };
    let state = match osfs::metadata(&resolved) {
        Ok(metadata) if metadata.is_dir() => TargetState::Directory,
        Ok(_) => TargetState::File,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => TargetState::Missing,
        Err(error) => TargetState::Unavailable(error.to_string()),
    };
    LinkTarget {
        path,
        resolved,
        state,
    }
}

fn reparse(path: &Path) -> Reparse {
    let target = osfs::read_link(path).ok().map(osfs::plain);
    let kind = match crate::winops::WinPlatform.link_kind(path) {
        Some(LinkKind::Symbolic) => Some("Symbolic link"),
        Some(LinkKind::Junction) => Some("Junction"),
        _ => None,
    };
    if let Some(kind) = kind {
        return Reparse {
            kind: kind.to_owned(),
            target: target.map(|target| link_target(path, target)),
        };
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
    Reparse { kind, target: None }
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
    let w = crate::platform::wstr::wide(&root);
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
    let md = match osfs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            record_error(t, path, error);
            return;
        }
    };
    let cluster = cluster(path);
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
        let entries = match osfs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                record_error(t, &dir, error);
                continue;
            }
        };
        count_entries(&dir, entries, t, &mut stack, stop, cluster);
        tick(t);
    }
}

fn count_entries(
    directory: &Path,
    mut entries: impl Iterator<Item = std::io::Result<osfs::DirEntry>>,
    totals: &mut Totals,
    stack: &mut Vec<PathBuf>,
    stop: &AtomicBool,
    cluster: u64,
) {
    while !stop.load(Ordering::Relaxed) {
        let Some(entry) = entries.next() else {
            break;
        };
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                record_error(totals, directory, error);
                continue;
            }
        };
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) => {
                record_error(totals, &entry.path(), error);
                continue;
            }
        };
        if metadata.is_dir() {
            totals.folders += 1;
            if !metadata.file_type().is_symlink() {
                stack.push(entry.path());
            }
        } else {
            totals.files += 1;
            totals.size += metadata.len();
            totals.on_disk += on_disk(
                &entry.path(),
                metadata.len(),
                metadata.file_attributes(),
                cluster,
            );
        }
    }
}

fn record_error(totals: &mut Totals, path: &Path, error: std::io::Error) {
    totals.unreadable += 1;
    record_diagnostic(totals, path, &error);
}

fn record_diagnostic(totals: &mut Totals, path: &Path, error: &impl std::fmt::Display) {
    if totals.errors.len() < MAX_ERRORS {
        totals.errors.push(format!("{}: {error}", path.display()));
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
    use std::{fs, sync::atomic::AtomicU64};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-native-props-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
                eprintln!("Owned native Properties fixture cleanup failed: {error}");
            }
        }
    }

    #[test]
    fn unavailable_lock_lookup_keeps_native_metadata_and_its_diagnostic_through_totals() {
        let fixture = Fixture::new();
        let literal = fixture.0.join("native. ");
        let alias = fixture.0.join("native");
        osfs::write(&literal, b"original").unwrap();
        fs::write(&alias, b"alias").unwrap();
        let mut first = None;
        let state = gather(
            std::slice::from_ref(&literal),
            &AtomicBool::new(false),
            |state| {
                first = Some(state.clone());
            },
        );
        assert!(first.unwrap().item.unwrap().holder_error.is_some());
        let item = state.item.as_ref().unwrap();
        assert_eq!(item.size, 8);
        assert!(item.holders.is_empty() && item.holder_error.is_some());
        assert!(state.totals.done && state.totals.unreadable == 0);
        assert_eq!((state.totals.files, state.totals.size), (1, 8));
        assert!(state.totals.errors[0].contains("Lock-holder lookup failed"));
        assert_eq!(osfs::read(&literal).unwrap(), b"original");
        assert_eq!(fs::read(alias).unwrap(), b"alias");
    }

    #[test]
    fn reads_links_streams_and_sizes() {
        let fixture = Fixture::new();
        let dir = &fixture.0;
        let file = dir.join("a.txt");
        fs::write(&file, vec![b'x'; 10_000]).unwrap();
        fs::hard_link(&file, dir.join("b.txt")).unwrap();
        let mut zone = file.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        fs::write(&zone, "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();

        let it = item(&file, &AtomicBool::new(false)).unwrap();
        assert_eq!(it.size, 10_000);
        assert_eq!(it.links, Some(2));
        assert!(it.on_disk.is_some_and(|d| d >= 10_000));
        assert_eq!(it.streams, vec![("Zone.Identifier".to_owned(), 26)]);
        assert!(it.owner.is_some());
        unblock(&file).unwrap();
        assert!(streams(&file).is_empty());

        set_attr(&file, READONLY, true).unwrap();
        assert!(item(&file, &AtomicBool::new(false)).unwrap().attrs & READONLY != 0);
        set_attr(&file, READONLY, false).unwrap();

        let mut t = Totals::default();
        walk(dir, &mut t, &AtomicBool::new(false), &mut |_| {});
        assert_eq!((t.files, t.folders, t.size), (2, 0, 20_000));
        assert!(t.on_disk >= 20_000);
    }

    #[test]
    fn entry_errors_are_bounded_without_losing_readable_siblings_or_advancing_after_cancel() {
        let fixture = Fixture::new();
        fs::write(fixture.0.join("file.txt"), b"owned").unwrap();
        let folder = fixture.0.join("folder");
        fs::create_dir(&folder).unwrap();
        let entries = std::iter::repeat_with(|| {
            Err(std::io::Error::other("injected directory entry failure"))
        })
        .take(20)
        .chain(osfs::read_dir(&fixture.0).unwrap());
        let mut totals = Totals::default();
        let mut pending = Vec::new();
        count_entries(
            &fixture.0,
            entries,
            &mut totals,
            &mut pending,
            &AtomicBool::new(false),
            4096,
        );
        assert_eq!((totals.files, totals.folders, totals.size), (1, 1, 5));
        assert_eq!(pending, [folder]);
        assert_eq!(totals.unreadable, 20);
        assert!(!totals.errors.is_empty() && totals.errors.len() < 20);
        assert!(totals.errors[0].contains("injected directory entry failure"));
        count_entries(
            &fixture.0,
            std::iter::from_fn(|| panic!("Cancelled Properties enumeration advanced its iterator")),
            &mut totals,
            &mut pending,
            &AtomicBool::new(true),
            4096,
        );
    }

    #[test]
    fn target_kind_and_missing_status_are_captured_not_requeried_by_presentation() {
        let fixture = Fixture::new();
        let path = fixture.0.join("target");
        let parent = fixture.0.join("sub");
        fs::create_dir(&parent).unwrap();
        let link = parent.join("link");
        fs::write(&path, b"owned").unwrap();
        let original = link_target(&link, path.clone());
        assert!(matches!(original.state, TargetState::File));
        let relative = link_target(&link, PathBuf::from(r"..\target"));
        assert_eq!(relative.path, PathBuf::from(r"..\target"));
        assert_eq!(relative.resolved, path);
        assert!(matches!(relative.state, TargetState::File));
        fs::remove_file(&path).unwrap();
        assert!(matches!(original.state, TargetState::File));
        assert!(matches!(
            link_target(&link, path.clone()).state,
            TargetState::Missing
        ));
        fs::create_dir(&path).unwrap();
        assert!(matches!(
            link_target(&link, path).state,
            TargetState::Directory
        ));
    }
}
