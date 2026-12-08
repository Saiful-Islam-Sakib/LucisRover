//! Windows networking: computers on the local network (the shell's Network folder, which uses
//! the same discovery as Explorer), a computer's shared folders, signing in to protected shares,
//! and mapping/disconnecting network drives. Everything here blocks; call it from worker threads.

use std::path::{Component, Path, PathBuf, Prefix};

use crate::wstr::wide;

use windows::{
    Win32::{
        Foundation::{HWND, WIN32_ERROR},
        NetworkManagement::{
            NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree},
            WNet::{
                CONNECT_INTERACTIVE, CONNECT_PROMPT, CONNECT_TEMPORARY, CONNECT_UPDATE_PROFILE,
                NET_CONNECT_FLAGS, NETRESOURCEW, RESOURCETYPE_ANY, RESOURCETYPE_DISK,
                WNetAddConnection3W, WNetCancelConnection2W, WNetGetLastErrorW,
            },
        },
        Storage::FileSystem::{GetLogicalDrives, NetShareEnum, SHARE_INFO_1, STYPE_SPECIAL},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree},
        UI::Shell::{
            BHID_EnumItems, FOLDERID_NetworkFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
            SHGetKnownFolderItem, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
        },
    },
    core::{PCWSTR, PWSTR},
};

const ERROR_MORE_DATA: u32 = 234;
const ERROR_EXTENDED_ERROR: u32 = 1208;
const ERROR_CANCELLED: u32 = 1223;
const ERROR_SESSION_CREDENTIAL_CONFLICT: u32 = 1219;
const ERROR_OPEN_FILES: u32 = 2401;
const ERROR_DEVICE_IN_USE: u32 = 2404;
const ERROR_ALREADY_ASSIGNED: u32 = 85;
const ERROR_BAD_NET_NAME: u32 = 67;
const STYPE_MASK: u32 = 0xFF;
const STYPE_DISKTREE: u32 = 0;

fn from_ptr(p: PWSTR) -> String {
    if p.is_null() {
        String::new()
    } else {
        // SAFETY: Native callers retain the owner of this null-terminated string while decoding.
        unsafe { p.to_string() }.unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub struct Computer {
    /// Name as Explorer shows it.
    pub name: String,
    /// `\\NAME`
    pub path: PathBuf,
}

/// Computers that network discovery has found. Empty when discovery is off or nothing answers.
/// Lists computers on the LAN, calling `found` for each as the shell reports it (a full pass can
/// take ~30 s on networks where discovery is off).
pub fn discover(mut found: impl FnMut(&Computer)) -> Vec<Computer> {
    // SAFETY: COM interfaces remain on this worker thread. Shell-allocated strings are
    // decoded and freed while their owning interfaces are still live.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(folder) =
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None)
        else {
            return Vec::new();
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return Vec::new();
        };
        let mut out: Vec<Computer> = Vec::new();
        loop {
            let mut got = [None];
            let mut n = 0;
            if items.Next(&mut got, Some(&mut n)).is_err() || n == 0 {
                break;
            }
            let Some(item) = got[0].take() else { break };
            let parsing = display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING);
            let Some(server) = lucis_rover_core::path::server_of(Path::new(&parsing)) else {
                continue;
            };
            if out.iter().any(|c| c.name.eq_ignore_ascii_case(server)) {
                continue;
            }
            let shown = display_name(&item, SIGDN_NORMALDISPLAY);
            let computer = Computer {
                name: if shown.is_empty() {
                    server.to_owned()
                } else {
                    shown
                },
                path: lucis_rover_core::path::server_path(server),
            };
            found(&computer);
            out.push(computer);
        }
        out.sort_by_key(|c| c.name.to_lowercase());
        out
    }
}

unsafe fn display_name(item: &IShellItem, kind: SIGDN) -> String {
    // SAFETY: The live shell item returns an owned task-allocated, null-terminated string.
    // It is decoded before exactly one CoTaskMemFree.
    unsafe {
        match item.GetDisplayName(kind) {
            Ok(p) => {
                let s = from_ptr(p);
                CoTaskMemFree(Some(p.0 as *const _));
                s
            }
            Err(_) => String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Share {
    pub name: String,
    pub remark: String,
    pub path: PathBuf,
    /// Administrative shares such as `C$` and `ADMIN$`.
    pub hidden: bool,
}

/// Why a network request failed.
#[derive(Debug, Clone)]
pub struct NetError {
    pub code: u32,
    pub message: String,
}

impl NetError {
    fn new(code: u32) -> Self {
        Self {
            code,
            message: message(code),
        }
    }

    /// The server wants different credentials (or any at all).
    pub fn needs_sign_in(&self) -> bool {
        matches!(self.code, 5 | 86 | 1244 | 1326 | 1327 | 1330 | 1907 | 2202)
    }

    pub fn cancelled(&self) -> bool {
        self.code == ERROR_CANCELLED
    }
}

/// The folders `server` shares (disk shares only; printers and IPC are skipped).
pub fn shares(server: &str) -> Result<Vec<Share>, NetError> {
    let name = wide(format!(r"\\{server}"));
    let mut out = Vec::new();
    let mut resume = 0u32;
    loop {
        let mut buf: *mut u8 = std::ptr::null_mut();
        let (mut read, mut total) = (0u32, 0u32);
        // SAFETY: The server string is terminated; output pointers remain valid for the call.
        // A returned allocation is retained until its reported records have been copied.
        let status = unsafe {
            NetShareEnum(
                PCWSTR(name.as_ptr()),
                1,
                &mut buf,
                MAX_PREFERRED_LENGTH,
                &mut read,
                &mut total,
                Some(&mut resume),
            )
        };
        if status != 0 && status != ERROR_MORE_DATA {
            if !buf.is_null() {
                // SAFETY: NetShareEnum returned this allocation; no references remain.
                unsafe { NetApiBufferFree(Some(buf as *const _)) };
            }
            return Err(NetError::new(status));
        }
        if !buf.is_null() {
            // SAFETY: A level-one successful/partial reply owns `read` SHARE_INFO_1 records.
            let infos =
                unsafe { std::slice::from_raw_parts(buf as *const SHARE_INFO_1, read as usize) };
            for info in infos {
                let ty = info.shi1_type.0;
                if ty & STYPE_MASK != STYPE_DISKTREE {
                    continue;
                }
                let share = from_ptr(info.shi1_netname);
                out.push(Share {
                    path: PathBuf::from(format!(r"\\{server}\{share}\")),
                    hidden: ty & STYPE_SPECIAL.0 != 0 || share.ends_with('$'),
                    remark: from_ptr(info.shi1_remark),
                    name: share,
                });
            }
            // SAFETY: All record strings have been copied; this releases their owning allocation.
            unsafe { NetApiBufferFree(Some(buf as *const _)) };
        }
        if status != ERROR_MORE_DATA {
            break;
        }
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    Ok(out)
}

/// The connection root for a network path: `\\server\share` for a share or anything in it,
/// `\\server\IPC$` for a bare computer (signing in there lets its share list load).
pub fn connection_root(path: &Path) -> Option<String> {
    if let Some(server) = lucis_rover_core::path::server_of(path) {
        return Some(format!(r"\\{server}\IPC$"));
    }
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => Some(format!(
                r"\\{}\{}",
                server.to_string_lossy(),
                share.to_string_lossy()
            )),
            _ => None,
        },
        _ => None,
    }
}

/// Shows Windows' own "Enter network credentials" dialog for `remote` and connects with them.
/// `Err` with [`NetError::cancelled`] when the user closes it.
pub fn sign_in(owner: HWND, remote: &str) -> Result<(), NetError> {
    let ipc = remote.to_ascii_uppercase().ends_with(r"\IPC$");
    connect(
        owner,
        None,
        remote,
        if ipc {
            RESOURCETYPE_ANY
        } else {
            RESOURCETYPE_DISK
        },
        CONNECT_INTERACTIVE | CONNECT_PROMPT | CONNECT_TEMPORARY,
    )
}

/// Maps `letter` to `remote`. Windows asks for a password itself when the share needs one.
pub fn map_drive(
    owner: HWND,
    letter: char,
    remote: &str,
    reconnect: bool,
    other_credentials: bool,
) -> Result<(), NetError> {
    let mut flags = CONNECT_INTERACTIVE;
    flags |= if reconnect {
        CONNECT_UPDATE_PROFILE
    } else {
        CONNECT_TEMPORARY
    };
    if other_credentials {
        flags |= CONNECT_PROMPT;
    }
    connect(
        owner,
        Some(&format!("{letter}:")),
        remote,
        RESOURCETYPE_DISK,
        flags,
    )
}

fn connect(
    owner: HWND,
    local: Option<&str>,
    remote: &str,
    ty: windows::Win32::NetworkManagement::WNet::NET_RESOURCE_TYPE,
    flags: NET_CONNECT_FLAGS,
) -> Result<(), NetError> {
    let mut local = local.map(wide);
    let mut remote = wide(remote);
    let res = NETRESOURCEW {
        dwType: ty,
        lpLocalName: local
            .as_mut()
            .map_or(PWSTR::null(), |l| PWSTR(l.as_mut_ptr())),
        lpRemoteName: PWSTR(remote.as_mut_ptr()),
        ..Default::default()
    };
    let owner = (!owner.is_invalid()).then_some(owner);
    // SAFETY: Resource strings remain live and terminated during this synchronous call.
    // Windows manages any credential dialog; no password pointers are supplied.
    let r = unsafe { WNetAddConnection3W(owner, &res, PCWSTR::null(), PCWSTR::null(), flags) };
    check(r)
}

/// Disconnects a mapped drive and forgets it at sign-in. With `force`, open files are closed.
pub fn disconnect(letter: char, force: bool) -> Result<(), NetError> {
    let name = wide(format!("{letter}:"));
    // SAFETY: The terminated local name remains valid throughout the synchronous call.
    let r = unsafe { WNetCancelConnection2W(PCWSTR(name.as_ptr()), CONNECT_UPDATE_PROFILE, force) };
    check(r)
}

pub fn files_open(e: &NetError) -> bool {
    matches!(e.code, ERROR_OPEN_FILES | ERROR_DEVICE_IN_USE)
}

fn check(r: WIN32_ERROR) -> Result<(), NetError> {
    match r.0 {
        0 => Ok(()),
        ERROR_EXTENDED_ERROR => {
            let mut code = 0u32;
            let mut text = [0u16; 512];
            let mut provider = [0u16; 128];
            // SAFETY: Both writable slices and the error output remain valid for the call.
            unsafe {
                let _ = WNetGetLastErrorW(&mut code, &mut text, &mut provider);
            }
            let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
            let message = String::from_utf16_lossy(&text[..end]).trim().to_owned();
            Err(NetError {
                code,
                message: if message.is_empty() {
                    self::message(code)
                } else {
                    message
                },
            })
        }
        code => Err(NetError::new(code)),
    }
}

fn message(code: u32) -> String {
    match code {
        ERROR_SESSION_CREDENTIAL_CONFLICT => {
            "You're already connected to this computer with a different user name. Disconnect \
             its mapped drives (or sign out) first, then try again."
                .into()
        }
        ERROR_ALREADY_ASSIGNED => "That drive letter is already in use.".into(),
        ERROR_BAD_NET_NAME => "The share name wasn't found on that computer.".into(),
        53 => "The computer can't be found. Check the name and that it's turned on.".into(),
        ERROR_OPEN_FILES | ERROR_DEVICE_IN_USE => {
            "Files on this drive are still open in other programs.".into()
        }
        5 => "Access is denied.".into(),
        1326 => "The user name or password is incorrect.".into(),
        ERROR_CANCELLED => "Cancelled.".into(),
        c => {
            let s = std::io::Error::from_raw_os_error(c as i32).to_string();
            match s.rfind(" (os error") {
                Some(i) => s[..i].to_owned(),
                None => s,
            }
        }
    }
}

/// Drive letters not in use, Z first (like Explorer's Map Network Drive).
pub fn free_letters() -> Vec<char> {
    // SAFETY: This process-wide read accepts no caller-owned pointers.
    let used = unsafe { GetLogicalDrives() };
    (b'D'..=b'Z')
        .rev()
        .filter(|&b| used & (1 << (b - b'A')) == 0)
        .map(char::from)
        .collect()
}

/// What the user typed as a share address, as a path Windows' networking understands:
/// `\\server\share`, `//server/share` or an http(s) WebDAV address.
pub fn remote_from_input(input: &str) -> Option<String> {
    let s = input.trim().trim_matches('"');
    if let Some(dav) = lucis_rover_core::path::webdav_unc(s) {
        return Some(dav.to_string_lossy().into_owned());
    }
    let s = s.replace('/', "\\");
    let p = Path::new(&s);
    match p.components().next() {
        Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::UNC(..)) => {
            Some(s.trim_end_matches('\\').to_owned())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_addresses() {
        assert_eq!(
            remote_from_input(r" //nas/media/ ").as_deref(),
            Some(r"\\nas\media")
        );
        assert_eq!(remote_from_input(r"\\nas").as_deref(), None);
        assert_eq!(remote_from_input(r"C:\x").as_deref(), None);
        assert_eq!(
            remote_from_input("https://h/dav").as_deref(),
            Some(r"\\h@SSL\DavWWWRoot\dav")
        );
        assert_eq!(
            connection_root(Path::new(r"\\nas\media\films\x")).as_deref(),
            Some(r"\\nas\media")
        );
        assert_eq!(
            connection_root(Path::new(r"\\nas")).as_deref(),
            Some(r"\\nas\IPC$")
        );
    }
}
