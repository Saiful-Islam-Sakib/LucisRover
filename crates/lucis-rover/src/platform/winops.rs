//! Windows services for file operations: fast copy, Recycle Bin, lock holders, file clipboard.

use lucis_rover_core::tasks::CancelToken;
use lucis_rover_ops::{
    osfs,
    platform::{CopyResult, Platform, RestoreReceipt, TrashError, TrashReceipt, TrashResult},
    step::{LinkKind, OwnedFile, Ticket},
};
use lucis_rover_platform::fs::FileReference;
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, GlobalFree, HANDLE, HGLOBAL, POINT},
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetDriveTypeW, GetLongPathNameW,
            GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
        },
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE},
            RestartManager::{
                CCH_RM_SESSION_KEY, RM_APP_TYPE, RM_PROCESS_INFO, RmCritical, RmEndSession,
                RmExplorer, RmForceShutdown, RmGetList, RmRegisterResources, RmShutdown,
                RmStartSession,
            },
        },
        UI::Shell::{DROPFILES, DragQueryFileW, HDROP},
    },
    core::{PCWSTR, PWSTR, w},
};

const DRIVE_FIXED: u32 = 3;

use crate::platform::wstr::{from_wide, from_wide_os, wide_path};

pub(super) fn io_error(e: windows::core::Error) -> io::Error {
    lucis_rover_platform::error::io_error(e)
}

pub(super) fn move_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    lucis_rover_platform::fs::move_no_replace(source, destination)
}

/// The root of the volume holding `path` ("C:\", a mount folder, or "\\server\share\").
pub fn volume_root(path: &Path) -> Option<PathBuf> {
    let p = wide_path(path);
    let mut buf = [0u16; 1024];
    unsafe { GetVolumePathNameW(PCWSTR(p.as_ptr()), &mut buf) }.ok()?;
    Some(plain_path(from_wide_os(&buf)))
}

/// Drops the `\\?\` prefix [`wide_path`] may have added, so results look like ordinary paths.
fn plain_path(s: OsString) -> PathBuf {
    lucis_rover_core::path::plain_path(PathBuf::from(s))
}

pub struct WinPlatform;

impl Platform for WinPlatform {
    fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
        move_no_replace(src, dst)
    }

    fn volume_id(&self, path: &Path) -> Option<String> {
        let root = volume_root(path)?;
        let r = wide_path(&root);
        let mut name = [0u16; 64];
        if unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(r.as_ptr()), &mut name) }.is_ok() {
            Some(from_wide(&name))
        } else {
            Some(root.to_string_lossy().to_lowercase())
        }
    }

    fn free_space(&self, path: &Path) -> Option<u64> {
        let p = wide_path(path);
        let mut free = 0u64;
        unsafe { GetDiskFreeSpaceExW(PCWSTR(p.as_ptr()), Some(&mut free), None, None) }.ok()?;
        Some(free)
    }

    fn copy_file(
        &self,
        src: &Path,
        dst: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> io::Result<u64> {
        lucis_rover_platform::fs::copy::copied_bytes(self.copy_file_owned(src, dst, progress))
    }

    fn copy_file_owned(
        &self,
        src: &Path,
        dst: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> CopyResult {
        lucis_rover_platform::fs::copy_file(src, dst, progress)
    }

    fn can_trash(&self, path: &Path) -> bool {
        let Some(root) = volume_root(path) else {
            return false;
        };
        let r = wide_path(&root);
        unsafe { GetDriveTypeW(PCWSTR(r.as_ptr())) == DRIVE_FIXED }
    }

    fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
        super::recycle::trash(paths, cancel)
    }

    fn trash_owned(&self, files: &[OwnedFile], cancel: &CancelToken) -> TrashResult {
        let mut receipts = Vec::new();
        for file in files {
            let result =
                recycle_bin_for(&file.path).and_then(|bin| recycle_owned_into(file, &bin, cancel));
            match result {
                Ok(ticket) => receipts.push(TrashReceipt {
                    requested: file.path.clone(),
                    ticket,
                    complete: true,
                }),
                Err(error) => {
                    let mut error = TrashError::new(file.path.clone(), error);
                    error.receipts = receipts;
                    return Err(error);
                }
            }
        }
        Ok(receipts)
    }

    fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<RestoreReceipt> {
        let (original, _) = read_info_file(&ticket.handle)?;
        if osfs::plain(original) != osfs::plain(ticket.original.clone()) {
            return Err(io::Error::other("the Recycle Bin entry changed"));
        }
        let data = super::recycle::data_path(&ticket.handle)?;
        let reference = FileReference::open(&data)?;
        reference.move_at_no_replace(&data, dst)?;
        let cleanup_error = match osfs::remove_file(&ticket.handle) {
            Ok(()) => None,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => Some(error),
        };
        Ok(RestoreReceipt {
            destination: Some(reference.identity()),
            cleanup_error,
        })
    }

    fn lock_holders(&self, path: &Path) -> Vec<String> {
        if path.is_dir() {
            return Vec::new();
        }
        with_rm_session(path, |_, list| {
            list.iter()
                .map(|i| format!("{} (PID {})", i.name, i.pid))
                .collect()
        })
        .unwrap_or_default()
    }

    fn create_link(&self, kind: LinkKind, target: &Path, link: &Path) -> io::Result<()> {
        match kind {
            LinkKind::Junction => lucis_rover_platform::fs::links::create_junction(target, link)
                .map(|_| ())
                .map_err(|error| error.error),
            _ => lucis_rover_ops::platform::make_link(kind, target, link),
        }
    }
}

/// A program the Restart Manager says has a file open.
struct Holder {
    name: String,
    pid: u32,
    kind: RM_APP_TYPE,
}

/// Opens a Restart Manager session for `path`, lists who has it open and runs `f`.
fn with_rm_session<T>(path: &Path, f: impl FnOnce(u32, &[Holder]) -> T) -> Option<T> {
    let mut session = 0u32;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    if unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) }.0 != 0 {
        return None;
    }
    let p = wide_path(path);
    let files = [PCWSTR(p.as_ptr())];
    let mut out = None;
    if unsafe { RmRegisterResources(session, Some(&files), None, None) }.0 == 0 {
        let mut infos = vec![RM_PROCESS_INFO::default(); 8];
        loop {
            let (mut needed, mut count, mut reasons) = (0u32, infos.len() as u32, 0u32);
            let r = unsafe {
                RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    Some(infos.as_mut_ptr()),
                    &mut reasons,
                )
            };
            if r == ERROR_MORE_DATA {
                infos.resize(needed as usize + 4, RM_PROCESS_INFO::default());
                continue;
            }
            if r.0 == 0 {
                let list: Vec<Holder> = infos[..count as usize]
                    .iter()
                    .map(|i| Holder {
                        name: from_wide(&i.strAppName),
                        pid: i.Process.dwProcessId,
                        kind: i.ApplicationType,
                    })
                    .collect();
                out = Some(f(session, &list));
            }
            break;
        }
    }
    unsafe {
        let _ = RmEndSession(session);
    }
    out
}

/// Asks the programs that have `path` open to close (like Windows Update does), or ends them
/// when `force`. Refuses for Explorer, system-critical processes and this app itself.
pub fn close_lock_holders(path: &Path, force: bool) -> Result<(), String> {
    with_rm_session(path, |session, list| {
        if list.is_empty() {
            return Ok(());
        }
        let me = std::process::id();
        if let Some(h) = list.iter().find(|h| h.pid == me) {
            return Err(format!(
                "{} (this app) has it open; close its preview or viewer first.",
                h.name
            ));
        }
        if let Some(h) = list.iter().find(|h| h.kind == RmCritical) {
            return Err(format!(
                "{} is part of Windows and can't be closed.",
                h.name
            ));
        }
        if let Some(h) = list.iter().find(|h| h.kind == RmExplorer) {
            return Err(format!(
                "{} has it open. Close the Explorer window or its preview pane.",
                h.name
            ));
        }
        let flags = if force { RmForceShutdown.0 as u32 } else { 0 };
        let r = unsafe { RmShutdown(session, flags, None) };
        match r.0 {
            0 => Ok(()),
            // ERROR_FAIL_NOACTION_REBOOT / ERROR_FAIL_SHUTDOWN: something refused to close.
            350 | 351 => Err(if force {
                "Some programs couldn't be ended (a service may need administrator rights)."
                    .to_owned()
            } else {
                "Some programs didn't close (they may be asking to save). Save your work there, \
                 or choose End programs."
                    .to_owned()
            }),
            1223 => Err("Cancelled.".to_owned()),
            c => Err(format!(
                "Windows couldn't close them: {}",
                io::Error::from_raw_os_error(c as i32)
            )),
        }
    })
    .unwrap_or_else(|| Err("Windows couldn't tell which programs have it open.".to_owned()))
}
/// Expands 8.3 short names. The path's parent must exist; the name itself may not.
pub(super) fn long_path(path: &Path) -> PathBuf {
    let try_long = |p: &Path| -> Option<PathBuf> {
        let w = wide_path(p);
        let n = unsafe { GetLongPathNameW(PCWSTR(w.as_ptr()), None) };
        if n == 0 {
            return None;
        }
        let mut buf = vec![0u16; n as usize];
        let n = unsafe { GetLongPathNameW(PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
        (n > 0 && n < buf.len()).then(|| plain_path(from_wide_os(&buf[..n])))
    };
    if let Some(p) = try_long(path) {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => {
            try_long(parent).map_or_else(|| path.to_path_buf(), |p| p.join(name))
        }
        _ => path.to_path_buf(),
    }
}

/// Moves `path` into this user's `$Recycle.Bin` folder the way the shell does: a `$R…` data item
/// plus a `$I…` record of where it came from. Used for paths the shell can't handle; Explorer
/// lists these, though it may not be able to restore them (we can).
pub(super) fn recycle_directly(path: &Path, cancel: &CancelToken) -> io::Result<Ticket> {
    recycle_into(path, &recycle_bin_for(path)?, cancel)
}

fn recycle_bin_for(path: &Path) -> io::Result<PathBuf> {
    let root = volume_root(path).ok_or_else(|| io::Error::other("no volume for this path"))?;
    let sid = user_sid().ok_or_else(|| io::Error::other("couldn't read the user's SID"))?;
    let bin = root.join("$Recycle.Bin").join(sid);
    if !osfs::exists(&bin) {
        return Err(io::Error::other(
            "this drive's Recycle Bin hasn't been set up yet; delete permanently instead",
        ));
    }
    Ok(bin)
}

fn recycle_into(path: &Path, bin: &Path, cancel: &CancelToken) -> io::Result<Ticket> {
    recycle_into_with_id(path, bin, cancel, random_id)
}

fn recycle_owned_into(file: &OwnedFile, bin: &Path, cancel: &CancelToken) -> io::Result<Ticket> {
    let reference = FileReference::open(&file.path)?;
    if reference.identity() != file.identity {
        return Err(io::Error::other(
            "the copied path now identifies a different file; it was not recycled",
        ));
    }
    recycle_into_with_move(&file.path, bin, cancel, random_id, |src, dst| {
        reference.move_at_no_replace(src, dst)
    })
}

fn recycle_into_with_id(
    path: &Path,
    bin: &Path,
    cancel: &CancelToken,
    next_id: impl FnMut() -> String,
) -> io::Result<Ticket> {
    recycle_into_with_move(path, bin, cancel, next_id, move_no_replace)
}

fn recycle_into_with_move(
    path: &Path,
    bin: &Path,
    cancel: &CancelToken,
    mut next_id: impl FnMut() -> String,
    move_item: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<Ticket> {
    use std::os::windows::fs::OpenOptionsExt;
    check_recycle_cancel(cancel)?;
    let md = osfs::symlink_metadata(path)?;
    let size = if md.is_dir() {
        tree_size(path, cancel)?
    } else {
        md.len()
    };
    let (info, data, mut record) = loop {
        check_recycle_cancel(cancel)?;
        let id = next_id();
        let mut name = OsString::from(format!("$I{id}"));
        if !md.is_dir()
            && let Some(ext) = path.extension()
        {
            name.push(".");
            name.push(ext);
        }
        let info = bin.join(name);
        let data = super::recycle::data_path(&info)?;
        match osfs::symlink_metadata(&data) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(1)
            .open(osfs::os_path(&info))
        {
            Ok(record) => break (info, data, record),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    let record_reference = FileReference::from_file(&record).map_err(|error| {
        io::Error::other(format!(
            "couldn't identify the newly created Recycle Bin record {}: {error}; the unused record was retained",
            info.display()
        ))
    })?;
    let result = (|| {
        record.write_all(&info_file_bytes(path, size, SystemTime::now()))?;
        record.flush()?;
        check_recycle_cancel(cancel)?;
        move_item(path, &data)
    })();
    drop(record);
    if let Err(error) = result {
        return Err(match record_reference.discard() {
            Ok(()) => error,
            Err(cleanup) => io::Error::other(format!(
                "{error}; couldn't remove the unused Recycle Bin record: {cleanup}"
            )),
        });
    }
    Ok(Ticket {
        original: path.to_path_buf(),
        handle: info,
    })
}

fn check_recycle_cancel(cancel: &CancelToken) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
    } else {
        Ok(())
    }
}

/// A version 2 `$I` record: header, size, deletion time, then the original path.
pub(super) fn info_file_bytes(original: &Path, size: u64, when: SystemTime) -> Vec<u8> {
    // FILETIME: 100 ns ticks since 1601-01-01.
    const EPOCH_GAP: u64 = 11_644_473_600;
    let since = when
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let filetime =
        (since.as_secs() + EPOCH_GAP) * 10_000_000 + u64::from(since.subsec_nanos() / 100);
    let name = crate::platform::wstr::wide(original);
    let mut out = Vec::with_capacity(28 + name.len() * 2);
    out.extend(2i64.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(filetime.to_le_bytes());
    out.extend((name.len() as u32).to_le_bytes());
    for c in name {
        out.extend(c.to_le_bytes());
    }
    out
}

fn random_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    let mut n = RandomState::new().hash_one(SystemTime::now());
    (0..6)
        .map(|_| {
            let d = (n % 36) as u8;
            n /= 36;
            (if d < 10 { b'0' + d } else { b'A' + d - 10 }) as char
        })
        .collect()
}

fn tree_size(dir: &Path, cancel: &CancelToken) -> io::Result<u64> {
    let mut total = 0u64;
    for item in osfs::read_dir(dir)? {
        check_recycle_cancel(cancel)?;
        let path = item?.path();
        let meta = osfs::symlink_metadata(&path)?;
        let size = if meta.is_dir() {
            tree_size(&path, cancel)?
        } else {
            meta.len()
        };
        total = total
            .checked_add(size)
            .ok_or_else(|| io::Error::other("the folder size is too large"))?;
    }
    Ok(total)
}

/// The current user's SID as text ("S-1-5-21-…"), the name of their Recycle Bin folder.
fn user_sid() -> Option<String> {
    use windows::Win32::{
        Foundation::{CloseHandle, HLOCAL, LocalFree},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut len = 0;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            len,
            &mut len,
        );
        let _ = CloseHandle(token);
        ok.ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

/// Parses a Recycle Bin `$I` file: (original path, deletion FILETIME).
pub(super) fn read_info_file(path: &Path) -> io::Result<(PathBuf, i64)> {
    const LIMIT: u64 = 128 << 10;
    let data = osfs::read_bounded(osfs::open_snapshot(path)?, LIMIT)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("the Recycle Bin record is too large"));
    }
    parse_info_file(&data).ok_or_else(|| io::Error::other("invalid Recycle Bin record"))
}

fn parse_info_file(data: &[u8]) -> Option<(PathBuf, i64)> {
    let le64 = |i: usize| Some(i64::from_le_bytes(data.get(i..i + 8)?.try_into().ok()?));
    let version = le64(0)?;
    let deleted = le64(16)?;
    let name_bytes = match version {
        1 => data.get(24..)?,
        2 => {
            let chars = u32::from_le_bytes(data.get(24..28)?.try_into().ok()?) as usize;
            data.get(28..28 + chars * 2)?
        }
        _ => return None,
    };
    let units: Vec<u16> = name_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = units.iter().position(|&unit| unit == 0)?;
    if end == 0 {
        return None;
    }
    let original = PathBuf::from(OsString::from_wide(&units[..end]));
    original.is_absolute().then_some((original, deleted))
}

fn open_clipboard() -> bool {
    for _ in 0..10 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    false
}

fn drop_effect_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

fn global_with(bytes: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).ok()?;
        let ptr = GlobalLock(h) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(h));
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(h);
        Some(h)
    }
}

/// Puts files on the clipboard the way Explorer does, so pasting works in either app.
pub fn set_clipboard_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    let header = DROPFILES {
        pFiles: std::mem::size_of::<DROPFILES>() as u32,
        pt: POINT::default(),
        fNC: false.into(),
        fWide: true.into(),
    };
    let mut bytes: Vec<u8> = unsafe {
        std::slice::from_raw_parts(
            &header as *const DROPFILES as *const u8,
            std::mem::size_of::<DROPFILES>(),
        )
    }
    .to_vec();
    for p in paths {
        for unit in p.as_os_str().encode_wide().chain([0]) {
            bytes.extend(unit.to_le_bytes());
        }
    }
    bytes.extend([0, 0]);
    let effect = if cut {
        DROPEFFECT_MOVE.0
    } else {
        DROPEFFECT_COPY.0 | 4 // copy | link, like Explorer
    };
    let (Some(files), Some(effect)) = (global_with(&bytes), global_with(&effect.to_le_bytes()))
    else {
        return Err("Out of memory.".into());
    };
    if !open_clipboard() {
        unsafe {
            let _ = GlobalFree(Some(files));
            let _ = GlobalFree(Some(effect));
        }
        return Err("Another program is using the clipboard.".into());
    }
    let ok = unsafe {
        EmptyClipboard().is_ok()
            && SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(files.0))).is_ok()
            && SetClipboardData(drop_effect_format(), Some(HANDLE(effect.0))).is_ok()
    };
    unsafe {
        let _ = CloseClipboard();
    }
    if ok {
        Ok(())
    } else {
        Err("Couldn't put the files on the clipboard.".into())
    }
}

pub fn clipboard_has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_ok()
}

/// Files on the clipboard (from this app or Explorer) and whether they were cut.
pub fn clipboard_files() -> Option<(Vec<PathBuf>, bool)> {
    if !clipboard_has_files() || !open_clipboard() {
        return None;
    }
    let result = unsafe {
        GetClipboardData(CF_HDROP.0 as u32).ok().map(|h| {
            let hdrop = HDROP(h.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let paths: Vec<PathBuf> = (0..count)
                .map(|i| {
                    let len = DragQueryFileW(hdrop, i, None) as usize;
                    let mut buf = vec![0u16; len + 1];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    PathBuf::from(OsString::from_wide(&buf[..len]))
                })
                .collect();
            let mut cut = false;
            if let Ok(h) = GetClipboardData(drop_effect_format()) {
                let ptr = GlobalLock(HGLOBAL(h.0)) as *const u32;
                if !ptr.is_null() {
                    let effect = ptr.read_unaligned();
                    cut = effect & DROPEFFECT_MOVE.0 != 0 && effect & DROPEFFECT_COPY.0 == 0;
                    let _ = GlobalUnlock(HGLOBAL(h.0));
                }
            }
            (paths, cut)
        })
    };
    unsafe {
        let _ = CloseClipboard();
    }
    result
}

/// Text on the clipboard; copied files come back as quoted paths (for pasting into a shell).
pub fn clipboard_text() -> Option<String> {
    if let Some((paths, _)) = clipboard_files() {
        let quoted: Vec<String> = paths
            .iter()
            .map(|p| format!("'{}'", p.to_string_lossy().replace('\'', "''")))
            .collect();
        return Some(quoted.join(" "));
    }
    const CF_UNICODETEXT: u32 = 13;
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() || !open_clipboard() {
        return None;
    }
    let text = unsafe {
        GetClipboardData(CF_UNICODETEXT).ok().and_then(|h| {
            let ptr = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            let _ = GlobalUnlock(HGLOBAL(h.0));
            Some(s)
        })
    };
    unsafe {
        let _ = CloseClipboard();
    }
    text
}

/// Empties the clipboard (after a cut-and-paste, like Explorer).
pub fn clear_clipboard() {
    if open_clipboard() {
        unsafe {
            let _ = EmptyClipboard();
            let _ = CloseClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_ops::{
        exec::{self, Conflict, ErrorChoice, Observer, Options, Progress, Resolution, StepError},
        platform::{TrashError, TrashReceipt},
        step::Step,
    };

    #[derive(Default)]
    struct Audit {
        errors: usize,
    }
    impl Observer for Audit {
        fn progress(&mut self, _: &Progress) {}
        fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
            (Resolution::KeepBoth, false)
        }
        fn error(&mut self, _: &StepError) -> ErrorChoice {
            self.errors += 1;
            ErrorChoice::Skip
        }
    }

    #[test]
    fn owned_restore_reports_metadata_cleanup_without_losing_confirmed_undo() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = crate::archive::tests::Temp::new("owned-restore-cleanup");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"restorable source").unwrap();
        let ticket = recycle_into(&source, &bin, &CancelToken::default()).unwrap();
        let mut journal = lucis_rover_ops::journal::Journal::default();
        let entry = journal
            .record(
                "Owned recycle".into(),
                &exec::Report {
                    done: 1,
                    undoable: true,
                    undo: vec![Step::Restore(vec![ticket.clone()])],
                    ..exec::Report::default()
                },
            )
            .unwrap();
        let pending = journal.prepare_undo(entry).unwrap();
        let held = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(lucis_rover_core::path::os_path(&ticket.handle))
            .unwrap();
        let mut audit = Audit::default();
        let report = exec::execute(
            vec![Step::Restore(vec![ticket.clone()])],
            &WinPlatform,
            Options::default(),
            &exec::Control::default(),
            &mut audit,
        );
        assert_eq!(osfs::read(&source).unwrap(), b"restorable source");
        assert!(osfs::exists(&ticket.handle));
        assert_eq!(report.done, 1);
        assert!(report.undoable);
        assert_eq!(
            report.undo,
            vec![Step::TrashOwned(vec![OwnedFile {
                path: source.clone(),
                identity: FileReference::open(&source).unwrap().identity(),
            }])]
        );
        assert_eq!(report.results, vec![source]);
        assert!(
            report.errors.is_empty(),
            "confirmed Undo must still complete"
        );
        assert_eq!(
            report.warnings.len(),
            1,
            "metadata cleanup was silently ignored"
        );
        assert_eq!(report.warnings[0].path, ticket.handle);
        assert_eq!(
            report.warnings[0].kind,
            lucis_rover_core::error::FsErrorKind::InUse
        );
        assert_eq!(audit.errors, 0, "confirmed restoration must not be retried");
        journal.finish(pending, &report);
        assert!(journal.next_undo().is_none());
        let redo = journal.next_redo().unwrap();
        assert_eq!(redo.id, entry);
        assert_eq!(redo.redo, report.undo);
        drop(held);
        osfs::remove_file(&ticket.handle).unwrap();
    }

    #[test]
    fn owned_restore_never_overwrites_a_recreated_destination() {
        let temp = crate::archive::tests::Temp::new("owned-restore-destination");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"restorable source").unwrap();
        let ticket = recycle_into(&source, &bin, &CancelToken::default()).unwrap();
        osfs::write(&source, b"new external destination").unwrap();
        let result = WinPlatform.restore(&ticket, &source);
        assert_eq!(osfs::read(&source).unwrap(), b"new external destination");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            osfs::read(&super::super::recycle::data_path(&ticket.handle).unwrap()).unwrap(),
            b"restorable source"
        );
        assert!(osfs::exists(&ticket.handle));
    }

    #[test]
    fn owned_native_moves_reject_null_paths_without_moving_their_prefix_aliases() {
        let temp = crate::archive::tests::Temp::new("owned-native-move-null");
        let source = temp.0.join("source.txt");
        let destination = temp.0.join("destination.txt");
        osfs::write(&source, b"original source").unwrap();
        let malformed = |path: &Path| {
            let mut name = path.as_os_str().to_os_string();
            name.push(OsString::from_wide(&[0, u16::from(b'x')]));
            PathBuf::from(name)
        };
        for (src, dst) in [
            (malformed(&source), destination.clone()),
            (source.clone(), malformed(&destination)),
        ] {
            assert_eq!(
                move_no_replace(&src, &dst).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(osfs::read(&source).unwrap(), b"original source");
            assert!(!osfs::exists(&destination));
        }
    }

    #[test]
    fn owned_move_never_overwrites_a_destination_recreated_after_recycling() {
        struct RecreatedDestination {
            bin: PathBuf,
        }
        impl Platform for RecreatedDestination {
            fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
                WinPlatform.move_no_replace(src, dst)
            }

            fn can_trash(&self, _: &Path) -> bool {
                true
            }
            fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
                assert_eq!(paths.len(), 1);
                let path = &paths[0];
                let ticket = recycle_into(path, &self.bin, cancel)
                    .map_err(|error| TrashError::new(path.clone(), error))?;
                osfs::write(path, b"new external destination").unwrap();
                Ok(vec![TrashReceipt {
                    requested: path.clone(),
                    ticket,
                    complete: true,
                }])
            }
        }
        let temp = crate::archive::tests::Temp::new("owned-move-destination-race");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        let destination = temp.0.join("destination.txt");
        osfs::write(&source, b"incoming source").unwrap();
        osfs::write(&destination, b"old destination").unwrap();
        let mut audit = Audit::default();
        let report = exec::execute(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 15,
            }],
            &RecreatedDestination { bin },
            Options {
                policy: exec::Policy::Overwrite,
                ..Options::default()
            },
            &exec::Control::default(),
            &mut audit,
        );
        assert_eq!(
            osfs::read(&destination).unwrap(),
            b"new external destination"
        );
        assert_eq!(osfs::read(&source).unwrap(), b"incoming source");
        assert_eq!(report.done, 0);
        assert!(report.undoable);
        assert_eq!(audit.errors, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(
            report.errors[0].kind,
            lucis_rover_core::error::FsErrorKind::AlreadyExists
        );
        let [Step::Restore(tickets)] = report.undo.as_slice() else {
            panic!(
                "old destination lost its restore receipt: {:?}",
                report.undo
            );
        };
        assert_eq!(
            osfs::read(&super::super::recycle::data_path(&tickets[0].handle).unwrap()).unwrap(),
            b"old destination"
        );
    }

    #[test]
    fn owned_native_no_replace_moves_preserve_case_only_renames() {
        let temp = crate::archive::tests::Temp::new("owned-move-case-only");
        let source = temp.0.join("Case.txt");
        let destination = temp.0.join("case.txt");
        osfs::write(&source, b"case-only source").unwrap();
        let report = exec::execute(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 16,
            }],
            &WinPlatform,
            Options::default(),
            &exec::Control::default(),
            &mut Audit::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(osfs::read(&destination).unwrap(), b"case-only source");
        assert_eq!(
            osfs::read_dir(&temp.0)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name(),
            "case.txt"
        );
        let undo = exec::execute(
            report.undo,
            &WinPlatform,
            Options::default(),
            &exec::Control::default(),
            &mut Audit::default(),
        );
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert_eq!(osfs::read(&source).unwrap(), b"case-only source");
        assert_eq!(
            osfs::read_dir(&temp.0)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name(),
            "Case.txt"
        );
    }

    #[test]
    fn owned_native_moves_keep_both_when_file_and_folder_names_clash() {
        for source_is_dir in [false, true] {
            let temp = crate::archive::tests::Temp::new("owned-move-type-clash");
            let source = temp.0.join("source");
            let destination = temp.0.join("destination");
            if source_is_dir {
                osfs::create_dir(&source).unwrap();
                osfs::write(&source.join("data.txt"), b"source contents").unwrap();
                osfs::write(&destination, b"existing destination").unwrap();
            } else {
                osfs::write(&source, b"source contents").unwrap();
                osfs::create_dir(&destination).unwrap();
                osfs::write(&destination.join("data.txt"), b"existing destination").unwrap();
            }
            let report = exec::execute(
                vec![Step::Move {
                    src: source.clone(),
                    dst: destination.clone(),
                    size: 0,
                }],
                &WinPlatform,
                Options::default(),
                &exec::Control::default(),
                &mut Audit::default(),
            );
            assert!(report.errors.is_empty(), "{:?}", report.errors);
            assert_eq!(report.done, 1);
            assert!(!osfs::exists(&source));
            let [created] = report.results.as_slice() else {
                panic!("missing completed move destination: {:?}", report.results);
            };
            let (created, existing) = if source_is_dir {
                (created.join("data.txt"), destination)
            } else {
                (created.clone(), destination.join("data.txt"))
            };
            assert_eq!(osfs::read(&created).unwrap(), b"source contents");
            assert_eq!(osfs::read(&existing).unwrap(), b"existing destination");
        }
    }

    #[test]
    fn owned_bin_round_trip_preserves_non_unicode_suffixes_and_display_aliases() {
        let temp = crate::archive::tests::Temp::new("owned-native-bin");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let name = |unit| OsString::from_wide(&[u16::from(b'f'), u16::from(b'.'), unit]);
        let original = temp.0.join(name(0xd800));
        let alias = temp.0.join(name(0xfffd));
        osfs::write(&original, b"raw source").unwrap();
        osfs::write(&alias, b"different display alias").unwrap();
        let ticket = recycle_into(&original, &bin, &CancelToken::default()).unwrap();
        assert!(!osfs::exists(&original));
        assert_eq!(ticket.handle.extension(), original.extension());
        assert_eq!(read_info_file(&ticket.handle).unwrap().0, original);
        WinPlatform.restore(&ticket, &original).unwrap();
        assert_eq!(osfs::read(&original).unwrap(), b"raw source");
        assert_eq!(osfs::read(&alias).unwrap(), b"different display alias");
        assert!(!osfs::exists(&ticket.handle));
        lucis_rover_ops::platform::remove_all(&temp.0).unwrap();
    }

    #[test]
    fn direct_recycling_never_overwrites_colliding_owned_bin_records_or_data() {
        let temp = crate::archive::tests::Temp::new("owned-bin-collision");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"source").unwrap();
        let old_info = bin.join("$IFIRST.txt");
        let old_data = bin.join("$RSECOND.txt");
        osfs::write(&old_info, b"older record").unwrap();
        osfs::write(&old_data, b"older data").unwrap();
        let mut ids = ["FIRST", "SECOND", "THIRD"].into_iter();
        let ticket = recycle_into_with_id(&source, &bin, &CancelToken::default(), || {
            ids.next()
                .expect("collision retries should be bounded")
                .to_owned()
        })
        .unwrap();
        assert_eq!(ticket.handle, bin.join("$ITHIRD.txt"));
        assert_eq!(osfs::read(&old_info).unwrap(), b"older record");
        assert_eq!(osfs::read(&old_data).unwrap(), b"older data");
        assert_eq!(
            osfs::read(&super::super::recycle::data_path(&ticket.handle).unwrap()).unwrap(),
            b"source"
        );
    }

    #[test]
    fn guarded_owned_bin_recycling_preserves_native_names_and_rejects_foreign_sources() {
        let temp = crate::archive::tests::Temp::new("guarded-owned-bin");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("copied.txt.");
        let alias = temp.0.join("copied.txt");
        osfs::write(&source, b"owned copy").unwrap();
        osfs::write(&alias, b"plain alias").unwrap();
        let owned = OwnedFile {
            path: source.clone(),
            identity: FileReference::open(&source).unwrap().identity(),
        };
        let ticket = recycle_owned_into(&owned, &bin, &CancelToken::default()).unwrap();
        assert_eq!(read_info_file(&ticket.handle).unwrap().0, source);
        WinPlatform.restore(&ticket, &source).unwrap();
        assert_eq!(osfs::read(&source).unwrap(), b"owned copy");
        assert_eq!(osfs::read(&alias).unwrap(), b"plain alias");
        let retained = temp.0.join("retained");
        osfs::rename(&source, &retained).unwrap();
        osfs::write(&source, b"foreign replacement").unwrap();
        assert!(recycle_owned_into(&owned, &bin, &CancelToken::default()).is_err());
        assert_eq!(osfs::read(&source).unwrap(), b"foreign replacement");
        assert_eq!(osfs::read(&retained).unwrap(), b"owned copy");
        assert_eq!(osfs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn direct_recycling_keeps_a_data_collision_created_after_record_reservation() {
        let temp = crate::archive::tests::Temp::new("owned-bin-reservation-race");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"source data").unwrap();
        let error = recycle_into_with_move(
            &source,
            &bin,
            &CancelToken::default(),
            || "RACE".to_owned(),
            |src, dst| {
                osfs::write(dst, b"competing bin data").unwrap();
                move_no_replace(src, dst)
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(osfs::read(&source).unwrap(), b"source data");
        assert_eq!(
            osfs::read(&bin.join("$RRACE.txt")).unwrap(),
            b"competing bin data"
        );
        assert!(!osfs::exists(&bin.join("$IRACE.txt")));
    }

    #[test]
    fn cancellation_before_direct_recycling_creates_no_record_and_keeps_the_source() {
        let temp = crate::archive::tests::Temp::new("owned-bin-cancel");
        let source = temp.0.join("source.txt");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        osfs::write(&source, b"source").unwrap();
        let cancel = CancelToken::default();
        cancel.cancel();
        assert_eq!(
            recycle_into(&source, &bin, &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(osfs::read(&source).unwrap(), b"source");
        assert_eq!(osfs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn receipt_reader_rejects_oversized_or_unterminated_owned_metadata() {
        let temp = crate::archive::tests::Temp::new("owned-bin-malformed");
        let info = temp.0.join("$Ibad.txt");
        osfs::write(&info, vec![0; (128 << 10) + 2]).unwrap();
        assert!(
            read_info_file(&info)
                .unwrap_err()
                .to_string()
                .contains("too large")
        );
        let mut bytes = info_file_bytes(
            Path::new(r"C:\source\original.txt"),
            1,
            SystemTime::UNIX_EPOCH,
        );
        let length = bytes.len();
        bytes[length - 2..].copy_from_slice(&u16::from(b'x').to_le_bytes());
        osfs::write(&info, bytes).unwrap();
        assert!(
            read_info_file(&info)
                .unwrap_err()
                .to_string()
                .contains("invalid")
        );
    }

    #[test]
    fn expands_non_unicode_special_paths_without_changing_the_filename() {
        let temp = crate::archive::tests::Temp::new("native-long-path");
        let name = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16]);
        let original = temp.0.join(&name);
        osfs::write(&original, b"exact native file").unwrap();
        let expanded = long_path(&original);
        assert_eq!(expanded.file_name(), Some(name.as_os_str()));
        assert_eq!(osfs::read(&expanded).unwrap(), b"exact native file");
        lucis_rover_ops::platform::remove_all(&temp.0).unwrap();
    }

    #[test]
    fn parses_info_files() {
        let dir = std::env::temp_dir().join(format!("mp-info-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let original: Vec<u16> = r"C:\Users\x\report.txt".encode_utf16().chain([0]).collect();
        let mut data = Vec::new();
        data.extend(2i64.to_le_bytes());
        data.extend(1234i64.to_le_bytes());
        data.extend(99i64.to_le_bytes());
        data.extend((original.len() as u32).to_le_bytes());
        data.extend(original.iter().flat_map(|c| c.to_le_bytes()));
        let file = dir.join("$IABC123.txt");
        fs::write(&file, data).unwrap();
        let (path, time) = read_info_file(&file).unwrap();
        assert_eq!(path, PathBuf::from(r"C:\Users\x\report.txt"));
        assert_eq!(time, 99);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn same_volume_ids_for_one_drive() {
        let p = WinPlatform;
        let temp = std::env::temp_dir();
        assert!(p.volume_id(&temp).is_some());
        assert_eq!(
            p.volume_id(&temp),
            p.volume_id(&temp.join("does-not-exist"))
        );
        assert!(p.free_space(&temp).unwrap() > 0);
    }

    #[test]
    fn copies_with_progress_and_refuses_to_overwrite() {
        let dir = std::env::temp_dir().join(format!("mp-copy-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("a.bin"), dir.join("b.bin"));
        fs::write(&src, vec![7u8; 300_000]).unwrap();
        let mut last = 0;
        let n = WinPlatform
            .copy_file(&src, &dst, &mut |done| {
                last = done;
                true
            })
            .unwrap();
        assert_eq!((n, last), (300_000, 300_000));
        assert_eq!(fs::read(&dst).unwrap().len(), 300_000);
        assert!(WinPlatform.copy_file(&src, &dst, &mut |_| true).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn owned_native_copy_uses_the_selected_special_source_for_size_and_bytes() {
        let temp = crate::archive::tests::Temp::new("owned-copy-special-source");
        let alias = temp.0.join("source");
        osfs::write(&alias, b"alias").unwrap();
        for (index, name) in ["source.", "source "].into_iter().enumerate() {
            let source = temp.0.join(name);
            let destination = temp.0.join(format!("copied-{index}.txt"));
            osfs::write(&source, b"selected native source").unwrap();
            let copied = WinPlatform
                .copy_file(&source, &destination, &mut |_| true)
                .unwrap();
            assert_eq!(osfs::read(&destination).unwrap(), b"selected native source");
            assert_eq!(copied, b"selected native source".len() as u64);
        }
        assert_eq!(osfs::read(&alias).unwrap(), b"alias");
    }

    #[test]
    fn owned_native_copy_rejects_null_destinations_without_creating_the_prefix_alias() {
        let temp = crate::archive::tests::Temp::new("owned-copy-null");
        let source = temp.0.join("source.txt");
        let alias = temp.0.join("copied.txt");
        let mut name = alias.as_os_str().to_os_string();
        name.push(OsString::from_wide(&[0, u16::from(b'x')]));
        osfs::write(&source, b"original source").unwrap();
        let result = WinPlatform.copy_file(&source, &PathBuf::from(name), &mut |_| true);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(osfs::read(&source).unwrap(), b"original source");
        assert!(!osfs::exists(&alias));
        let mut name = source.as_os_str().to_os_string();
        name.push(OsString::from_wide(&[0, u16::from(b'x')]));
        let result = WinPlatform.copy_file(&PathBuf::from(name), &alias, &mut |_| true);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(osfs::read(&source).unwrap(), b"original source");
        assert!(!osfs::exists(&alias));
    }

    #[test]
    fn owned_native_copy_contains_progress_panics_and_cleans_partial_output() {
        const CASE: &str = "platform::winops::tests::owned_native_copy_contains_progress_panics_and_cleans_partial_output";
        const FIXTURE: &str = "LUCIS_ROVER_TEST_COPY_PANIC_FIXTURE";
        if let Some(root) = std::env::var_os(FIXTURE) {
            let root = PathBuf::from(root);
            let source = root.join("source.bin");
            let destination = root.join("copy.bin");
            let error = WinPlatform
                .copy_file(&source, &destination, &mut |done| {
                    if done > 0 {
                        panic!("owned copy progress panic");
                    }
                    true
                })
                .unwrap_err();
            assert!(error.to_string().contains("owned copy progress panic"));
            assert!(!osfs::exists(&destination));
            assert_eq!(osfs::read(&source).unwrap(), vec![7; 300_000]);
            return;
        }
        let temp = crate::archive::tests::Temp::new("owned-copy-panic-child");
        osfs::write(&temp.0.join("source.bin"), vec![7; 300_000]).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", CASE, "--nocapture"])
            .env(FIXTURE, &temp.0)
            .env("RUST_BACKTRACE", "0");
        let result =
            crate::platform::process::capture(&mut child, Duration::from_secs(60), None, 256 << 10)
                .unwrap();
        assert!(
            result.status.success(),
            "owned native panic probe exited {}:\n{}\n{}",
            result.status,
            result.stdout,
            result.stderr
        );
    }

    #[test]
    fn owned_native_copy_cancellation_removes_its_partial_output() {
        let temp = crate::archive::tests::Temp::new("owned-copy-cancel");
        let source = temp.0.join("source.bin");
        let destination = temp.0.join("copy.bin");
        osfs::write(&source, vec![7; 300_000]).unwrap();
        let error = WinPlatform
            .copy_file(&source, &destination, &mut |done| done == 0)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(osfs::read(&source).unwrap(), vec![7; 300_000]);
        assert!(!osfs::exists(&destination));
    }

    /// Touches the real Recycle Bin, so it only runs on request: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn trash_and_restore_round_trip() {
        let p = WinPlatform;
        let dir = std::env::temp_dir().join(format!("mp-trash-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("recycle me.txt");
        fs::write(&file, "hello").unwrap();
        assert!(p.can_trash(&file));
        let tickets = p
            .trash(std::slice::from_ref(&file), &CancelToken::default())
            .unwrap();
        assert!(!file.exists());
        assert_eq!(tickets.len(), 1);
        p.restore(&tickets[0].ticket, &file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore]
    fn ends_programs_that_lock_a_file() {
        use std::os::windows::process::CommandExt;
        let file = std::env::temp_dir().join(format!("mp-locked-{}.txt", std::process::id()));
        fs::write(&file, "x").unwrap();
        let script = format!(
            "$f = [IO.File]::Open('{}', 'Open', 'ReadWrite', 'None'); Start-Sleep 30",
            file.display()
        );
        // Its own (hidden) console: ending a console program closes the console it is attached to.
        let mut child = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &script])
            .creation_flags(crate::platform::process::CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while WinPlatform.lock_holders(&file).is_empty() {
            assert!(start.elapsed() < Duration::from_secs(15), "never locked");
            std::thread::sleep(Duration::from_millis(100));
        }
        close_lock_holders(&file, true).unwrap();
        assert!(child.wait().is_ok());
        assert!(WinPlatform.lock_holders(&file).is_empty());
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn junction_target_preserves_native_utf16_instead_of_its_display_alias() {
        for (name, alias_name) in [
            (OsString::from_wide(&[0xd800]), OsString::from("\u{fffd}")),
            (OsString::from("native. "), OsString::from("native")),
        ] {
            let temp = crate::archive::tests::Temp::new("junction-native-target");
            let native = temp.0.join(name);
            let alias = temp.0.join(alias_name);
            for (path, bytes) in [
                (&native, b"native".as_slice()),
                (&alias, b"alias".as_slice()),
            ] {
                osfs::create_dir(path).unwrap();
                osfs::write(&path.join("inside.txt"), bytes).unwrap();
            }
            let link = temp
                .0
                .join(OsString::from_wide(&[0xd801, b'.'.into(), b' '.into()]));
            let run = |steps| {
                exec::execute(
                    steps,
                    &WinPlatform,
                    Options::default(),
                    &exec::Control::default(),
                    &mut Audit::default(),
                )
            };
            let made = run(vec![Step::MakeLink {
                target: native.clone(),
                link: link.clone(),
                kind: LinkKind::Junction,
            }]);
            assert!(made.errors.is_empty(), "{:?}", made.errors);
            assert_eq!(osfs::read(&link.join("inside.txt")).unwrap(), b"native");
            let undone =
                run(serde_json::from_slice(&serde_json::to_vec(&made.undo).unwrap()).unwrap());
            assert!(undone.errors.is_empty(), "{:?}", undone.errors);
            assert!(!osfs::exists(&link));
            let restored =
                run(serde_json::from_slice(&serde_json::to_vec(&undone.undo).unwrap()).unwrap());
            assert!(restored.errors.is_empty(), "{:?}", restored.errors);
            assert_eq!(osfs::read(&link.join("inside.txt")).unwrap(), b"native");
            assert_eq!(osfs::read(&alias.join("inside.txt")).unwrap(), b"alias");
        }
    }

    #[test]
    fn junction_copy_and_cross_volume_move_preserve_the_link_not_its_contents() {
        use lucis_rover_ops::plan::{Kind, plan};

        struct CrossVolume;
        impl Platform for CrossVolume {
            fn volume_id(&self, _: &Path) -> Option<String> {
                None
            }

            fn move_no_replace(&self, _: &Path, _: &Path) -> io::Result<()> {
                Err(io::Error::from_raw_os_error(17))
            }

            fn create_link(&self, kind: LinkKind, target: &Path, link: &Path) -> io::Result<()> {
                WinPlatform.create_link(kind, target, link)
            }

            fn link_kind(&self, path: &Path) -> Option<LinkKind> {
                WinPlatform.link_kind(path)
            }
        }

        for kind in [Kind::Copy, Kind::Move] {
            let temp = crate::archive::tests::Temp::new("junction-transfer");
            let target = temp.0.join("target");
            let source = temp.0.join("source");
            let destination = temp.0.join("destination");
            osfs::create_dir(&target).unwrap();
            osfs::create_dir(&destination).unwrap();
            osfs::write(&target.join("inside.txt"), b"target bytes").unwrap();
            WinPlatform
                .create_link(LinkKind::Junction, &target, &source)
                .unwrap();
            let control = exec::Control::default();
            let planned = plan(
                kind,
                std::slice::from_ref(&source),
                &destination,
                &CrossVolume,
                &control,
            );
            assert!(planned.problems.is_empty());
            let report = exec::execute(
                planned.steps,
                &CrossVolume,
                Options::default(),
                &control,
                &mut Audit::default(),
            );
            assert!(report.errors.is_empty(), "{kind:?}: {:?}", report.errors);
            let copied = destination.join("source");
            assert_eq!(WinPlatform.link_kind(&copied), Some(LinkKind::Junction));
            assert_eq!(
                osfs::read(&copied.join("inside.txt")).unwrap(),
                b"target bytes"
            );
            assert_eq!(osfs::exists(&source), kind == Kind::Copy);
            assert_eq!(
                osfs::read(&target.join("inside.txt")).unwrap(),
                b"target bytes"
            );
            assert!(report.undoable);
            assert!(!report.undo.is_empty());
        }
    }

    #[test]
    fn junctions_are_made_undone_and_redone() {
        use lucis_rover_ops::{
            exec::{
                Control, ErrorChoice, Observer, Options, Progress, Resolution, StepError, execute,
            },
            step::Step,
        };
        struct Quiet;
        impl Observer for Quiet {
            fn progress(&mut self, _: &Progress) {}
            fn conflict(&mut self, _: &lucis_rover_ops::exec::Conflict) -> (Resolution, bool) {
                (Resolution::Skip, false)
            }
            fn error(&mut self, e: &StepError) -> ErrorChoice {
                panic!("{}", e.message());
            }
        }
        let run = |steps| {
            execute(
                steps,
                &WinPlatform,
                Options::default(),
                &Control::default(),
                &mut Quiet,
            )
        };
        let dir = std::env::temp_dir().join(format!("mp-junction-{}", std::process::id()));
        let target = dir.join("real folder");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("inside.txt"), "inside").unwrap();
        let link = dir.join("jump");
        let make = vec![Step::MakeLink {
            target: target.clone(),
            link: link.clone(),
            kind: LinkKind::Junction,
        }];
        let made = run(make.clone());
        assert_eq!(
            fs::read_to_string(link.join("inside.txt")).unwrap(),
            "inside"
        );
        assert_eq!(WinPlatform.link_kind(&link), Some(LinkKind::Junction));
        assert_eq!(WinPlatform.link_kind(&target), None);
        let undone = run(made.undo);
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(target.join("inside.txt").exists());
        assert!(matches!(
            undone.undo.as_slice(),
            [Step::RestoreLink { link: restored, snapshot }]
                if restored == &link && snapshot.kind() == LinkKind::Junction
        ));
        let persisted = serde_json::to_vec(&undone.undo).unwrap();
        run(serde_json::from_slice(&persisted).unwrap());
        assert_eq!(
            fs::read_to_string(link.join("inside.txt")).unwrap(),
            "inside"
        );
        fs::remove_dir(&link).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn info_files_round_trip() {
        let original = Path::new(r"C:\some\deep\folder\name.txt");
        let bytes = info_file_bytes(original, 42, SystemTime::UNIX_EPOCH);
        let path = std::env::temp_dir().join(format!("mp-info-rt-{}", std::process::id()));
        fs::write(&path, bytes).unwrap();
        let (p, when) = read_info_file(&path).unwrap();
        assert_eq!(p, original);
        assert_eq!(when, 116_444_736_000_000_000);
        let _ = fs::remove_file(path);
    }

    #[test]
    #[ignore = "uses the real Recycle Bin; run only in an explicitly authorized environment"]
    fn recycles_and_restores_long_and_special_paths() {
        let p = WinPlatform;
        let dir = std::env::temp_dir().join(format!("mp-trash-long-{}", std::process::id()));
        let deep = dir.join("d".repeat(120)).join("e".repeat(120));
        osfs::create_dir_all(&deep).unwrap();
        let long = deep.join("long file.txt");
        let special = dir.join("CON");
        osfs::write(&long, "long").unwrap();
        osfs::write(&special, "special").unwrap();
        let tickets = p
            .trash(&[long.clone(), special.clone()], &CancelToken::default())
            .unwrap();
        assert_eq!(tickets.len(), 2);
        assert!(!osfs::exists(&long) && !osfs::exists(&special));
        for t in &tickets {
            p.restore(&t.ticket, &t.ticket.original).unwrap();
        }
        assert_eq!(osfs::read(&long).unwrap(), b"long");
        assert_eq!(osfs::read(&special).unwrap(), b"special");
        let _ = fs::remove_dir_all(lucis_rover_core::path::os_path(&dir));
    }
}
