//! Windows services for file operations: fast copy, Recycle Bin, lock holders, file clipboard.

use lucis_rover_ops::{
    names::same_path,
    osfs,
    platform::Platform,
    step::{LinkKind, Ticket},
};
use std::{
    ffi::{OsString, c_void},
    fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, GlobalFree, HANDLE, HGLOBAL, HWND, POINT},
        Storage::FileSystem::{
            COPY_FILE_ALLOW_DECRYPTED_DESTINATION, COPY_FILE_FAIL_IF_EXISTS,
            COPY_FILE_NO_BUFFERING, COPYPROGRESSROUTINE_PROGRESS, CopyFileExW,
            FILE_ATTRIBUTE_REPARSE_POINT, FindClose, FindFirstFileW, GetDiskFreeSpaceExW,
            GetDriveTypeW, GetLongPathNameW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
            LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
            WIN32_FIND_DATAW,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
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
        UI::Shell::{
            DROPFILES, DragQueryFileW, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
            FOF_SILENT, FOF_WANTNUKEWARNING, HDROP, SHFILEOPSTRUCTW, SHFileOperationW,
        },
    },
    core::{PCWSTR, PWSTR, w},
};

const DRIVE_FIXED: u32 = 3;

use crate::platform::wstr::{from_wide, from_wide_os, wide_path};

fn io_error(e: windows::core::Error) -> io::Error {
    let code = e.code().0 as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        io::Error::other(e.message())
    }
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
        struct Ctx<'a> {
            progress: &'a mut dyn FnMut(u64) -> bool,
        }
        unsafe extern "system" fn routine(
            _total: i64,
            transferred: i64,
            _stream_size: i64,
            _stream_transferred: i64,
            _stream: u32,
            _reason: LPPROGRESS_ROUTINE_CALLBACK_REASON,
            _src: HANDLE,
            _dst: HANDLE,
            data: *const c_void,
        ) -> COPYPROGRESSROUTINE_PROGRESS {
            let ctx = unsafe { &mut *(data as *mut Ctx) };
            if (ctx.progress)(transferred as u64) {
                PROGRESS_CONTINUE
            } else {
                PROGRESS_CANCEL
            }
        }
        let size = fs::metadata(src)?.len();
        // Unbuffered I/O for big files: faster and doesn't flush everything else out of the cache.
        let mut flags = COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_ALLOW_DECRYPTED_DESTINATION;
        if size >= 256 << 20 {
            flags |= COPY_FILE_NO_BUFFERING;
        }
        let (s, d) = (wide_path(src), wide_path(dst));
        let mut ctx = Ctx { progress };
        let result = unsafe {
            CopyFileExW(
                PCWSTR(s.as_ptr()),
                PCWSTR(d.as_ptr()),
                Some(routine),
                Some(&mut ctx as *mut Ctx as *const c_void),
                None,
                flags,
            )
        };
        match result {
            Ok(()) => Ok(size),
            Err(e) => {
                let err = io_error(e);
                if err.raw_os_error() == Some(1235) {
                    Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
                } else {
                    Err(err)
                }
            }
        }
    }

    fn can_trash(&self, path: &Path) -> bool {
        let Some(root) = volume_root(path) else {
            return false;
        };
        let r = wide_path(&root);
        unsafe { GetDriveTypeW(PCWSTR(r.as_ptr())) == DRIVE_FIXED }
    }

    fn trash(&self, paths: &[PathBuf]) -> io::Result<Vec<Ticket>> {
        let since = SystemTime::now() - Duration::from_secs(2);
        // The Recycle Bin records long names, so 8.3 forms (C:\Users\SAIFUL~1) wouldn't match.
        let paths: Vec<PathBuf> = paths.iter().map(|p| long_path(p)).collect();
        // The shell can't recycle paths it can't name (260+ characters, `CON`, a trailing dot);
        // those go into the Recycle Bin folder directly.
        let (own, shell): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| {
            matches!(
                lucis_rover_core::path::os_path(p),
                std::borrow::Cow::Owned(_)
            )
        });
        let mut tickets = Vec::new();
        for p in &own {
            tickets.push(recycle_directly(p)?);
        }
        if shell.is_empty() {
            return Ok(tickets);
        }
        let paths = shell;
        let mut from: Vec<u16> = Vec::new();
        for p in &paths {
            from.extend(p.as_os_str().encode_wide());
            from.push(0);
        }
        from.push(0);
        let mut op = SHFILEOPSTRUCTW {
            hwnd: HWND::default(),
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            // Recycle silently, but still warn if something is too big for the Recycle Bin.
            fFlags: (FOF_ALLOWUNDO
                | FOF_NOCONFIRMATION
                | FOF_NOERRORUI
                | FOF_SILENT
                | FOF_WANTNUKEWARNING)
                .0 as u16,
            ..Default::default()
        };
        let code = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            SHFileOperationW(&mut op)
        };
        if code != 0 {
            return Err(shell_error(code));
        }
        if op.fAnyOperationsAborted.as_bool() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(tickets
            .into_iter()
            .chain(find_tickets(&paths, since))
            .collect())
    }

    fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<()> {
        let (original, _) = read_info_file(&ticket.handle).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "the item is no longer in the Recycle Bin",
            )
        })?;
        if !same_path(&original, &long_path(&ticket.original)) {
            return Err(io::Error::other("the Recycle Bin entry changed"));
        }
        let name = ticket
            .handle
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("$I"))
            .ok_or_else(|| io::Error::other("unexpected Recycle Bin entry"))?;
        let data = ticket.handle.with_file_name(format!("$R{name}"));
        osfs::rename(&data, dst)?;
        let _ = osfs::remove_file(&ticket.handle);
        Ok(())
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
            LinkKind::Junction => create_junction(target, link),
            _ => lucis_rover_ops::platform::make_link(kind, target, link),
        }
    }

    fn link_kind(&self, path: &Path) -> Option<LinkKind> {
        let mut data = WIN32_FIND_DATAW::default();
        let p = wide_path(path);
        let h = unsafe { FindFirstFileW(PCWSTR(p.as_ptr()), &mut data) }.ok()?;
        unsafe {
            let _ = FindClose(h);
        }
        if data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
            return None;
        }
        match data.dwReserved0 {
            IO_REPARSE_TAG_MOUNT_POINT => Some(LinkKind::Junction),
            IO_REPARSE_TAG_SYMLINK => Some(LinkKind::Symbolic),
            _ => None,
        }
    }
}

const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

/// Makes `link` a new folder that redirects to the folder `target` (a mount-point reparse
/// point, like `mklink /J`). Works without special rights, but only for local drives.
fn create_junction(target: &Path, link: &Path) -> io::Result<()> {
    use windows::Win32::{
        Foundation::{CloseHandle, GENERIC_WRITE},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_NONE,
            OPEN_EXISTING,
        },
        System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT},
    };
    let target = osfs::plain(std::path::absolute(target)?);
    let t = target.to_string_lossy().into_owned();
    if t.starts_with(r"\\") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "a junction can only point to a folder on a local drive (use a symbolic link)",
        ));
    }
    if !osfs::metadata(&target).is_ok_and(|m| m.is_dir()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a junction must point to an existing folder",
        ));
    }
    let subst: Vec<u16> = format!(r"\??\{t}").encode_utf16().collect();
    let print: Vec<u16> = t.encode_utf16().collect();
    let path_bytes = (subst.len() + print.len() + 2) * 2;
    let mut buf: Vec<u8> = Vec::with_capacity(16 + path_bytes);
    buf.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buf.extend(((8 + path_bytes) as u16).to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend(((subst.len() * 2) as u16).to_le_bytes());
    buf.extend(((subst.len() * 2 + 2) as u16).to_le_bytes());
    buf.extend(((print.len() * 2) as u16).to_le_bytes());
    for c in subst.iter().chain(&[0]).chain(&print).chain(&[0]) {
        buf.extend(c.to_le_bytes());
    }
    osfs::create_dir(link)?;
    let result = (|| {
        let p = wide_path(link);
        let h = unsafe {
            CreateFileW(
                PCWSTR(p.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        }
        .map_err(io_error)?;
        let r = unsafe {
            DeviceIoControl(
                h,
                FSCTL_SET_REPARSE_POINT,
                Some(buf.as_ptr().cast()),
                buf.len() as u32,
                None,
                0,
                None,
                None,
            )
        };
        unsafe {
            let _ = CloseHandle(h);
        }
        r.map_err(io_error)
    })();
    if result.is_err() {
        let _ = osfs::remove_dir(link);
    }
    result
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
fn long_path(path: &Path) -> PathBuf {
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

/// SHFileOperation returns its own DE_* codes for some failures; translate the common ones.
fn shell_error(code: i32) -> io::Error {
    match code {
        0x78 | 0x86 => io::Error::from_raw_os_error(5),
        0x7C | 0x402 => io::Error::from_raw_os_error(2),
        0x71..=0x8F | 0x400..=0x4FF | 0x10000 => {
            io::Error::other(format!("the shell reported error 0x{code:X}"))
        }
        c => io::Error::from_raw_os_error(c),
    }
}

/// Finds the Recycle Bin entries just created for `paths` (newest `$I` file per original path).
fn find_tickets(paths: &[PathBuf], since: SystemTime) -> Vec<Ticket> {
    let mut roots: Vec<PathBuf> = paths.iter().filter_map(|p| volume_root(p)).collect();
    roots.sort();
    roots.dedup();
    let mut best: Vec<Option<(SystemTime, PathBuf)>> = vec![None; paths.len()];
    for root in roots {
        let Ok(sids) = fs::read_dir(root.join("$Recycle.Bin")) else {
            continue;
        };
        for sid in sids.flatten() {
            let Ok(items) = fs::read_dir(sid.path()) else {
                continue;
            };
            for item in items.flatten() {
                let name = item.file_name();
                if !name.to_string_lossy().starts_with("$I") {
                    continue;
                }
                let Some(modified) = item.metadata().ok().and_then(|m| m.modified().ok()) else {
                    continue;
                };
                if modified < since {
                    continue;
                }
                let Some((original, _)) = read_info_file(&item.path()) else {
                    continue;
                };
                if let Some(i) = paths.iter().position(|p| same_path(p, &original))
                    && best[i].as_ref().is_none_or(|(t, _)| modified > *t)
                {
                    best[i] = Some((modified, item.path()));
                }
            }
        }
    }
    paths
        .iter()
        .zip(best)
        .filter_map(|(p, b)| {
            b.map(|(_, handle)| Ticket {
                original: p.clone(),
                handle,
            })
        })
        .collect()
}

/// Moves `path` into this user's `$Recycle.Bin` folder the way the shell does: a `$R…` data item
/// plus a `$I…` record of where it came from. Used for paths the shell can't handle; Explorer
/// lists these, though it may not be able to restore them (we can).
fn recycle_directly(path: &Path) -> io::Result<Ticket> {
    let root = volume_root(path).ok_or_else(|| io::Error::other("no volume for this path"))?;
    let sid = user_sid().ok_or_else(|| io::Error::other("couldn't read the user's SID"))?;
    let bin = root.join("$Recycle.Bin").join(sid);
    if !osfs::exists(&bin) {
        return Err(io::Error::other(
            "this drive's Recycle Bin hasn't been set up yet; delete permanently instead",
        ));
    }
    let md = osfs::symlink_metadata(path)?;
    let ext = if md.is_dir() {
        String::new()
    } else {
        path.extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default()
    };
    let size = if md.is_dir() {
        tree_size(path)
    } else {
        md.len()
    };
    let (info, data) = loop {
        let id = random_id();
        let info = bin.join(format!("$I{id}{ext}"));
        let data = bin.join(format!("$R{id}{ext}"));
        if !osfs::exists(&info) && !osfs::exists(&data) {
            break (info, data);
        }
    };
    osfs::write(&info, info_file_bytes(path, size, SystemTime::now()))?;
    if let Err(e) = osfs::rename(path, &data) {
        let _ = osfs::remove_file(&info);
        return Err(e);
    }
    Ok(Ticket {
        original: path.to_path_buf(),
        handle: info,
    })
}

/// A version 2 `$I` record: header, size, deletion time, then the original path.
fn info_file_bytes(original: &Path, size: u64, when: SystemTime) -> Vec<u8> {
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

fn tree_size(dir: &Path) -> u64 {
    let Ok(items) = osfs::read_dir(dir) else {
        return 0;
    };
    items
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => tree_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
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
fn read_info_file(path: &Path) -> Option<(PathBuf, i64)> {
    let data = osfs::read(path).ok()?;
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
    let wide: Vec<u16> = name_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    Some((PathBuf::from(OsString::from_wide(&wide)), deleted))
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
        let tickets = p.trash(std::slice::from_ref(&file)).unwrap();
        assert!(!file.exists());
        assert_eq!(tickets.len(), 1);
        p.restore(&tickets[0], &file).unwrap();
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
        assert_eq!(undone.undo, make);
        run(undone.undo);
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
        let tickets = p.trash(&[long.clone(), special.clone()]).unwrap();
        assert_eq!(tickets.len(), 2);
        assert!(!osfs::exists(&long) && !osfs::exists(&special));
        for t in &tickets {
            p.restore(t, &t.original).unwrap();
        }
        assert_eq!(osfs::read(&long).unwrap(), b"long");
        assert_eq!(osfs::read(&special).unwrap(), b"special");
        let _ = fs::remove_dir_all(lucis_rover_core::path::os_path(&dir));
    }
}
