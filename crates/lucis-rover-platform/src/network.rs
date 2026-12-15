//! Windows networking: computers on the local network (the shell's Network folder, which uses
//! the same discovery as Explorer), a computer's shared folders, signing in to protected shares,
//! and mapping/disconnecting network drives. Everything here blocks; call it from worker threads.

use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    com::Apartment,
    wstr::{wide, wide_checked},
};

use windows::{
    Win32::{
        Foundation::{HWND, WIN32_ERROR},
        NetworkManagement::{
            NetManagement::NetApiBufferFree,
            WNet::{
                CONNECT_INTERACTIVE, CONNECT_PROMPT, CONNECT_TEMPORARY, CONNECT_UPDATE_PROFILE,
                NET_CONNECT_FLAGS, NETRESOURCEW, RESOURCETYPE_ANY, RESOURCETYPE_DISK,
                WNetAddConnection3W, WNetCancelConnection2W, WNetGetConnectionW, WNetGetLastErrorW,
            },
        },
        Storage::FileSystem::{NetShareEnum, SHARE_INFO_1, STYPE_SPECIAL},
        System::Com::CoTaskMemFree,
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
const ERROR_NOT_CONNECTED: u32 = 2250;
const STYPE_MASK: u32 = 0xFF;
const STYPE_DISKTREE: u32 = 0;

fn from_ptr(p: PWSTR) -> Result<String, NetError> {
    if p.is_null() {
        Ok(String::new())
    } else {
        // SAFETY: Native callers retain the owner of this null-terminated string while decoding.
        unsafe { p.to_string() }.map_err(|error| NetError {
            code: 87,
            message: format!("A network name or description isn't valid Unicode: {error}"),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Computer {
    /// Name as Explorer shows it.
    pub name: String,
    /// `\\NAME`
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ReadReport<T> {
    pub items: Vec<T>,
    pub error: Option<NetError>,
    pub cancelled: bool,
}

impl<T> Default for ReadReport<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            error: None,
            cancelled: false,
        }
    }
}

/// Computers that network discovery has found. Empty when discovery is off or nothing answers.
/// Lists computers on the LAN, calling `found` for each as the shell reports it (a full pass can
/// take ~30 s on networks where discovery is off).
/// Cancellation is checked between native calls; it cannot interrupt a running shell provider.
pub fn discover(cancel: &AtomicBool, found: impl FnMut(&Computer)) -> ReadReport<Computer> {
    if cancel.load(Ordering::Relaxed) {
        return ReadReport {
            cancelled: true,
            ..Default::default()
        };
    }
    let apartment = Apartment::mta();
    let apartment = match apartment {
        Ok(apartment) => apartment,
        Err(error) => {
            return ReadReport {
                error: Some(NetError {
                    code: 0,
                    message: format!("Couldn't initialize network discovery: {error}"),
                }),
                ..Default::default()
            };
        }
    };
    let result = (|| {
        // SAFETY: This thread owns COM initialization. Returned interfaces are dropped
        // before the apartment and are never transferred to another thread.
        let folder = unsafe {
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None)
        }?;
        // SAFETY: The live folder is queried on its owning apartment thread.
        let items = unsafe { folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) }?;
        Ok::<_, windows::core::Error>((folder, items))
    })();
    let report = match result {
        Ok((folder, items)) => {
            let report = discover_using(cancel, found, || next_computer(&items, cancel));
            drop(items);
            drop(folder);
            report
        }
        Err(error) => ReadReport {
            error: Some(shell_error(error)),
            ..Default::default()
        },
    };
    drop(apartment);
    report
}

fn discover_using(
    cancel: &AtomicBool,
    mut found: impl FnMut(&Computer),
    mut next: impl FnMut() -> Result<Option<Computer>, NetError>,
) -> ReadReport<Computer> {
    let mut report = ReadReport::default();
    loop {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        match next() {
            Ok(Some(computer)) => {
                if !report
                    .items
                    .iter()
                    .any(|other: &Computer| same_computer(other, &computer))
                {
                    found(&computer);
                    report.items.push(computer);
                }
            }
            Ok(None) => {
                report.cancelled = cancel.load(Ordering::Relaxed);
                break;
            }
            Err(error) => {
                report.error = Some(error);
                break;
            }
        }
    }
    report
        .items
        .sort_by_key(|computer| computer.name.to_lowercase());
    report
}

pub fn same_computer(left: &Computer, right: &Computer) -> bool {
    match (
        lucis_rover_core::path::server_of(&left.path),
        lucis_rover_core::path::server_of(&right.path),
    ) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        _ => left.path == right.path,
    }
}

fn next_computer(
    items: &IEnumShellItems,
    cancel: &AtomicBool,
) -> Result<Option<Computer>, NetError> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut got = [None];
        let mut n = 0;
        // SAFETY: The enumerator remains on its initialized COM thread; output storage is valid.
        unsafe { items.Next(&mut got, Some(&mut n)) }.map_err(shell_error)?;
        if n == 0 {
            return Ok(None);
        }
        let item = got[0].take().ok_or_else(|| NetError {
            code: 0,
            message: "Windows network discovery returned an empty computer record.".into(),
        })?;
        let parsing = display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING)?;
        let Some(server) = lucis_rover_core::path::server_of(Path::new(&parsing)) else {
            continue;
        };
        let shown = display_name(&item, SIGDN_NORMALDISPLAY)?;
        return Ok(Some(Computer {
            name: if shown.is_empty() {
                server.to_owned()
            } else {
                shown
            },
            path: lucis_rover_core::path::server_path(server),
        }));
    }
}

fn shell_error(error: windows::core::Error) -> NetError {
    NetError {
        code: error.code().0 as u32,
        message: format!("Windows network discovery failed: {error}"),
    }
}

struct ShellText(PWSTR);

impl Drop for ShellText {
    fn drop(&mut self) {
        // SAFETY: This is the still-owned allocation returned by GetDisplayName.
        unsafe { CoTaskMemFree(Some(self.0.0 as *const _)) };
    }
}

fn display_name(item: &IShellItem, kind: SIGDN) -> Result<String, NetError> {
    // SAFETY: The shell item is live on this COM thread. The returned owned string is
    // guarded before fallible decoding and freed before its item/apartment are released.
    let text = ShellText(unsafe { item.GetDisplayName(kind) }.map_err(shell_error)?);
    from_ptr(text.0)
}

struct NetBuffer(*mut u8);

impl Drop for NetBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: NetShareEnum allocated this still-owned buffer.
            let status = unsafe { NetApiBufferFree(Some(self.0 as *const _)) };
            if status != 0 {
                eprintln!("Couldn't release a Windows network buffer (error {status}).");
            }
        }
    }
}

struct SharePage {
    items: Vec<Share>,
    entries_read: u32,
    next: Option<u32>,
    error: Option<NetError>,
}

/// Uses 64 KiB preferred native pages, retaining confirmed pages on failure/cancellation.
/// A running native call is not forcibly interrupted.
pub fn shares(server: &str, cancel: &AtomicBool) -> ReadReport<Share> {
    let name = match share_server_name(server) {
        Ok(name) => name,
        Err(error) => {
            return ReadReport {
                error: Some(error),
                ..Default::default()
            };
        }
    };
    shares_using(cancel, |resume| share_page(server, &name, resume))
}

fn share_server_name(server: &str) -> Result<Vec<u16>, NetError> {
    wide_checked(format!(r"\\{server}")).map_err(|error| NetError {
        code: 87,
        message: format!("Invalid network computer name: {error}"),
    })
}

fn shares_using(
    cancel: &AtomicBool,
    mut read: impl FnMut(u32) -> Result<SharePage, NetError>,
) -> ReadReport<Share> {
    let mut report = ReadReport::default();
    let mut resume = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        match read(resume) {
            Ok(page) => {
                report.items.extend(page.items);
                if let Some(error) = page.error {
                    report.error = Some(error);
                    break;
                }
                let Some(next) = page.next else { break };
                if next == resume && page.entries_read == 0 {
                    report.error = Some(NetError {
                        code: ERROR_MORE_DATA,
                        message:
                            "Windows share enumeration made no progress; the list is incomplete."
                                .into(),
                    });
                    break;
                }
                resume = next;
            }
            Err(error) => {
                report.error = Some(error);
                break;
            }
        }
    }
    report.items.sort_by_key(|share| share.name.to_lowercase());
    report
}

fn share_page(server: &str, name: &[u16], mut resume: u32) -> Result<SharePage, NetError> {
    let mut buffer = NetBuffer(std::ptr::null_mut());
    let (mut read, mut total) = (0u32, 0u32);
    // SAFETY: The server string is terminated; output pointers remain valid for the call.
    // The returned allocation is guarded through decoding, including error/unwind paths.
    let status = unsafe {
        NetShareEnum(
            PCWSTR(name.as_ptr()),
            1,
            &mut buffer.0,
            64 * 1024,
            &mut read,
            &mut total,
            Some(&mut resume),
        )
    };
    if status != 0 && status != ERROR_MORE_DATA {
        return Err(NetError::new(status));
    }
    let mut page = SharePage {
        items: Vec::new(),
        entries_read: read,
        next: (status == ERROR_MORE_DATA).then_some(resume),
        error: None,
    };
    if buffer.0.is_null() {
        if read != 0 {
            page.error = Some(NetError {
                code: 0,
                message: "Windows returned a missing share buffer; the list is incomplete.".into(),
            });
        }
        return Ok(page);
    }
    // SAFETY: A successful/partial level-one reply owns `read` records until buffer drops.
    let infos =
        unsafe { std::slice::from_raw_parts(buffer.0 as *const SHARE_INFO_1, read as usize) };
    for info in infos {
        let ty = info.shi1_type.0;
        if ty & STYPE_MASK != STYPE_DISKTREE {
            continue;
        }
        match (from_ptr(info.shi1_netname), from_ptr(info.shi1_remark)) {
            (Ok(name), Ok(remark)) if !name.is_empty() => page.items.push(Share {
                path: PathBuf::from(format!(r"\\{server}\{name}\")),
                hidden: ty & STYPE_SPECIAL.0 != 0 || name.ends_with('$'),
                remark,
                name,
            }),
            (name, remark) => {
                page.error =
                    Some(
                        name.err()
                            .or_else(|| remark.err())
                            .unwrap_or_else(|| NetError {
                                code: 0,
                                message:
                                    "Windows returned an unnamed share; the list is incomplete."
                                        .into(),
                            }),
                    );
                break;
            }
        }
    }
    Ok(page)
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

/// The connection root for a network path: `\\server\share` for a share or anything in it,
/// `\\server\IPC$` for a bare computer (signing in there lets its share list load).
pub fn connection_root(path: &Path) -> Option<PathBuf> {
    wide_checked(path.as_os_str()).ok()?;
    if let Some(server) = lucis_rover_core::path::server_of(path) {
        return Some(PathBuf::from(format!(r"\\{server}\IPC$")));
    }
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                let mut remote = OsString::from(r"\\");
                remote.push(server);
                remote.push("\\");
                remote.push(share);
                Some(PathBuf::from(remote))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Shows Windows' own "Enter network credentials" dialog for `remote` and connects with them.
/// `Err` with [`NetError::cancelled`] when the user closes it.
pub fn sign_in(owner: DialogParent, remote: &Path) -> Result<(), NetError> {
    let ipc = matches!(remote.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share)
            if share.to_str().is_some_and(|share| share.eq_ignore_ascii_case("IPC$"))));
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
    owner: DialogParent,
    letter: char,
    remote: &Path,
    reconnect: bool,
    other_credentials: bool,
) -> Result<(), NetError> {
    let local = drive_name(letter)?;
    let mut flags = CONNECT_INTERACTIVE;
    flags |= if reconnect {
        CONNECT_UPDATE_PROFILE
    } else {
        CONNECT_TEMPORARY
    };
    if other_credentials {
        flags |= CONNECT_PROMPT;
    }
    connect(owner, Some(&local), remote, RESOURCETYPE_DISK, flags)
}

#[derive(Debug)]
struct ConnectionNames {
    local: Option<Vec<u16>>,
    remote: Vec<u16>,
}

/// A borrowed parent identity, not ownership of a native window.
/// The UI must retain the parent until its synchronous connection request returns.
#[derive(Clone, Copy, Default)]
pub struct DialogParent(isize);

impl DialogParent {
    pub fn new(window: HWND) -> Self {
        Self(window.0 as isize)
    }

    fn window(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

impl ConnectionNames {
    fn new(local: Option<&str>, remote: &Path) -> Result<Self, NetError> {
        let invalid = |error: std::io::Error| NetError {
            code: 87,
            message: format!("Invalid network connection name: {error}"),
        };
        Ok(Self {
            local: local.map(wide_checked).transpose().map_err(invalid)?,
            remote: wide_checked(remote.as_os_str()).map_err(invalid)?,
        })
    }
}

fn drive_name(letter: char) -> Result<String, NetError> {
    let letter = letter.to_ascii_uppercase();
    if !letter.is_ascii_uppercase() {
        return Err(NetError {
            code: 87,
            message: "Select a drive letter from A to Z.".into(),
        });
    }
    Ok(format!("{letter}:"))
}

fn connect(
    owner: DialogParent,
    local: Option<&str>,
    remote: &Path,
    ty: windows::Win32::NetworkManagement::WNet::NET_RESOURCE_TYPE,
    flags: NET_CONNECT_FLAGS,
) -> Result<(), NetError> {
    let mut names = ConnectionNames::new(local, remote)?;
    let res = NETRESOURCEW {
        dwType: ty,
        lpLocalName: names
            .local
            .as_mut()
            .map_or(PWSTR::null(), |l| PWSTR(l.as_mut_ptr())),
        lpRemoteName: PWSTR(names.remote.as_mut_ptr()),
        ..Default::default()
    };
    let owner = owner.window();
    let owner = (!owner.is_invalid()).then_some(owner);
    // SAFETY: Resource strings remain live and terminated during this synchronous call.
    // Windows manages any credential dialog; no password pointers are supplied.
    let r = unsafe { WNetAddConnection3W(owner, &res, PCWSTR::null(), PCWSTR::null(), flags) };
    check(r)
}

/// Checks the reviewed remote before disconnecting only this local device.
/// WNet has no compare-and-disconnect operation: external remapping can still race the call.
pub fn disconnect(letter: char, remote: &Path, force: bool) -> Result<(), NetError> {
    disconnect_using(letter, remote, force, mapped_remote, |letter, force| {
        let name = wide(drive_name(letter)?);
        // SAFETY: The terminated local name remains valid throughout the synchronous call.
        let r =
            unsafe { WNetCancelConnection2W(PCWSTR(name.as_ptr()), CONNECT_UPDATE_PROFILE, force) };
        check(r)
    })
}

fn disconnect_using(
    letter: char,
    remote: &Path,
    force: bool,
    mut read: impl FnMut(char) -> Result<Option<PathBuf>, NetError>,
    cancel: impl FnOnce(char, bool) -> Result<(), NetError>,
) -> Result<(), NetError> {
    drive_name(letter)?;
    ConnectionNames::new(None, remote)?;
    let remote = lucis_rover_core::path::plain_path(remote.to_path_buf());
    if !unc_mapping(&remote) {
        return Err(NetError {
            code: 87,
            message: "The selected drive has no verified network target. Refresh drives before disconnecting.".into(),
        });
    }
    let current = read(letter)?.map(lucis_rover_core::path::plain_path);
    if current.as_ref() != Some(&remote) {
        return Err(NetError {
            code: 0,
            message: "The drive mapping changed or its exact native target doesn't match the selected target. Nothing was disconnected. Refresh drives; display aliases cannot authorize disconnection.".into(),
        });
    }
    cancel(letter, force)?;
    match read(letter) {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err(NetError {
            code: 0,
            message: "Windows accepted the disconnect, but the drive is still mapped or was remapped. Its final state is unconfirmed; inspect current connections before retrying.".into(),
        }),
        Err(error) => Err(NetError {
            code: 0,
            message: format!(
                "Windows accepted the disconnect, but its final state couldn't be checked: {}. Inspect current connections before retrying.",
                error.message
            ),
        }),
    }
}

fn unc_mapping(remote: &Path) -> bool {
    matches!(
        remote.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share)
                if !server.is_empty() && !share.is_empty())
    )
}

fn mapped_remote(letter: char) -> Result<Option<PathBuf>, NetError> {
    mapped_remote_using(letter, |name, remote, length| {
        // SAFETY: The terminated input and initialized output/count storage remain live;
        // length is the actual writable slice capacity in UTF-16 units.
        unsafe {
            WNetGetConnectionW(
                PCWSTR(name.as_ptr()),
                Some(PWSTR(remote.as_mut_ptr())),
                length,
            )
        }
    })
}

fn mapped_remote_using(
    letter: char,
    mut query: impl FnMut(&[u16], &mut [u16], &mut u32) -> WIN32_ERROR,
) -> Result<Option<PathBuf>, NetError> {
    let name = wide(drive_name(letter)?);
    let invalid = || {
        NetError {
        code: 0,
        message: "Windows returned an invalid, oversized or unstable network mapping. Its target cannot be verified.".into(),
    }
    };
    let mut buffer = vec![u16::MAX; 256];
    for _ in 0..4 {
        buffer.fill(u16::MAX);
        let mut length = buffer.len() as u32;
        let status = query(&name, &mut buffer, &mut length);
        match status.0 {
            ERROR_NOT_CONNECTED => return Ok(None),
            ERROR_MORE_DATA => {
                let required = length as usize;
                if required <= buffer.len() || required > 32_768 {
                    return Err(invalid());
                }
                buffer.resize(required, u16::MAX);
            }
            0 => {
                if length == 0 || length as usize > buffer.len() {
                    return Err(invalid());
                }
                let end = buffer
                    .iter()
                    .position(|&unit| unit == 0)
                    .ok_or_else(invalid)?;
                let remote = PathBuf::from(OsString::from_wide(&buffer[..end]));
                if !unc_mapping(&remote) {
                    return Err(invalid());
                }
                return Ok(Some(remote));
            }
            _ => check(status)?,
        }
    }
    Err(invalid())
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
            let status = unsafe { WNetGetLastErrorW(&mut code, &mut text, &mut provider) };
            Err(extended_error(status, code, &text))
        }
        code => Err(NetError::new(code)),
    }
}

fn extended_error(status: WIN32_ERROR, code: u32, text: &[u16]) -> NetError {
    if status.0 != 0 {
        return NetError {
            code: ERROR_EXTENDED_ERROR,
            message: format!(
                "Windows reported an extended network error, but its details couldn't be read: {}",
                message(status.0)
            ),
        };
    }
    let code = if code == 0 {
        ERROR_EXTENDED_ERROR
    } else {
        code
    };
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    let text = String::from_utf16_lossy(&text[..end]).trim().to_owned();
    NetError {
        code,
        message: if text.is_empty() { message(code) } else { text },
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
    let used = crate::fs::volume::logical_drive_mask();
    (b'D'..=b'Z')
        .rev()
        .filter(|&b| used & (1 << (b - b'A')) == 0)
        .map(char::from)
        .collect()
}

/// What the user typed as a share address, as a path Windows' networking understands:
/// `\\server\share`, `//server/share` or an http(s) WebDAV address.
pub fn remote_from_input(input: &str) -> Option<String> {
    remote_from_path(Path::new(input.trim().trim_matches('"')))?
        .into_os_string()
        .into_string()
        .ok()
}

/// Selected paths are literal; only editable text callers should trim quotes/whitespace.
pub fn remote_from_path(path: &Path) -> Option<PathBuf> {
    let mut units = wide_checked(path.as_os_str()).ok()?;
    if let Some(text) = path.to_str()
        && let Some(dav) = lucis_rover_core::path::webdav_unc(text)
    {
        wide_checked(dav.as_os_str()).ok()?;
        return Some(dav);
    }
    units.pop();
    for unit in &mut units {
        if *unit == b'/' as u16 {
            *unit = b'\\' as u16;
        }
    }
    while units.last() == Some(&(b'\\' as u16)) {
        units.pop();
    }
    let remote = PathBuf::from(OsString::from_wide(&units));
    unc_mapping(&remote).then_some(remote)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computer(host: &str, name: &str) -> Computer {
        Computer {
            name: name.into(),
            path: lucis_rover_core::path::server_path(host),
        }
    }

    fn share(name: &str) -> Share {
        Share {
            name: name.into(),
            remark: String::new(),
            path: PathBuf::from(format!(r"\\owned\{name}\")),
            hidden: false,
        }
    }

    #[test]
    fn discovery_retains_partial_hosts_and_errors_without_friendly_name_collisions() {
        let mut next = [
            Ok(Some(computer("owned-a", "Same label"))),
            Ok(Some(computer("owned-b", "Same label"))),
            Ok(Some(computer("OWNED-A", "Other label"))),
            Err(NetError::new(53)),
        ]
        .into_iter();
        let mut streamed = Vec::new();
        let report = discover_using(
            &AtomicBool::new(false),
            |computer| streamed.push(computer.path.clone()),
            || next.next().unwrap(),
        );
        assert_eq!(report.items.len(), 2);
        assert_eq!(streamed.len(), 2);
        assert!(!report.cancelled);
        assert_eq!(report.error.unwrap().code, 53);
        assert_ne!(streamed[0], streamed[1]);

        let cancel = AtomicBool::new(false);
        let report = discover_using(
            &cancel,
            |_| cancel.store(true, Ordering::Relaxed),
            || Ok(Some(computer("owned-a", "A"))),
        );
        assert!(report.cancelled && report.error.is_none());
        assert_eq!(report.items.len(), 1);
        let report = discover_using(
            &cancel,
            |_| panic!("cancelled stream ran"),
            || panic!("cancelled native enumeration ran"),
        );
        assert!(report.cancelled && report.items.is_empty() && report.error.is_none());
    }

    #[test]
    fn share_pages_keep_confirmed_results_on_failure_cancel_and_no_progress() {
        let cancel = AtomicBool::new(false);
        let report = shares_using(&cancel, |resume| {
            if resume == 0 {
                Ok(SharePage {
                    items: vec![share("first")],
                    entries_read: 1,
                    next: Some(12),
                    error: None,
                })
            } else {
                assert_eq!(resume, 12);
                Err(NetError::new(5))
            }
        });
        assert_eq!(report.items[0].name, "first");
        assert_eq!(report.items.len(), 1);
        assert!(report.error.unwrap().needs_sign_in());
        assert!(!report.cancelled);

        let report = shares_using(&cancel, |_| {
            cancel.store(true, Ordering::Relaxed);
            Ok(SharePage {
                items: vec![share("before-cancel")],
                entries_read: 1,
                next: Some(7),
                error: None,
            })
        });
        assert!(report.cancelled && report.error.is_none());
        assert_eq!(report.items[0].name, "before-cancel");

        let mut calls = 0;
        let report = shares_using(&AtomicBool::new(false), |resume| {
            calls += 1;
            Ok(SharePage {
                items: if calls == 1 {
                    vec![share("before-stall")]
                } else {
                    Vec::new()
                },
                entries_read: u32::from(calls == 1),
                next: Some(if calls == 1 { 12 } else { resume }),
                error: None,
            })
        });
        assert_eq!(calls, 2);
        assert_eq!(report.items[0].name, "before-stall");
        assert!(report.error.unwrap().message.contains("no progress"));

        let mut calls = 0;
        let report = shares_using(&AtomicBool::new(false), |resume| {
            assert_eq!(resume, 0);
            calls += 1;
            Ok(SharePage {
                items: vec![share(if calls == 1 {
                    "opaque-first"
                } else {
                    "opaque-last"
                })],
                entries_read: 1,
                next: (calls == 1).then_some(0),
                error: None,
            })
        });
        assert_eq!(calls, 2);
        assert_eq!(report.items.len(), 2);
        assert!(report.error.is_none());
    }

    #[test]
    fn invalid_native_text_and_embedded_nul_do_not_become_empty_or_alias_names() {
        let mut invalid = [0xd800, 0];
        let error = from_ptr(PWSTR(invalid.as_mut_ptr())).unwrap_err();
        assert!(error.message.contains("valid Unicode"));
        assert!(
            share_server_name("owned\0other")
                .unwrap_err()
                .message
                .contains("null")
        );
    }

    #[test]
    fn native_connection_builders_keep_selected_roots_and_reject_truncating_input() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        // A broken guard must not reach live WNet calls; exercise their actual input builders.
        let mut units: Vec<_> = r"\\owned".encode_utf16().chain([0xd800]).collect();
        units.extend(r"\share".encode_utf16().chain([0xd801]));
        let expected = units.clone();
        units.extend(r"\child".encode_utf16().chain([0xd802]));
        let selected = PathBuf::from(OsString::from_wide(&units));
        let root = connection_root(&selected).unwrap();
        assert_eq!(root.as_os_str().encode_wide().collect::<Vec<_>>(), expected);
        let names = ConnectionNames::new(None, &root).unwrap();
        assert_eq!(
            names.remote,
            expected.into_iter().chain([0]).collect::<Vec<_>>()
        );
        assert!(names.local.is_none());

        let nul = PathBuf::from(format!("{}\0other", r"\\owned\share"));
        assert!(connection_root(&nul).is_none());
        assert!(
            ConnectionNames::new(None, &nul)
                .unwrap_err()
                .message
                .contains("null")
        );
        assert!(ConnectionNames::new(Some("Z:\0alias"), Path::new(r"\\owned\share")).is_err());
        assert!(remote_from_input(nul.to_str().unwrap()).is_none());
        assert!(drive_name('\0').is_err() && drive_name('\\').is_err());
    }

    #[test]
    fn disconnect_rejects_changed_missing_failed_and_lossy_alias_targets_before_cancelling() {
        let native = PathBuf::from(OsString::from_wide(
            &r"\\owned\"
                .encode_utf16()
                .chain([0xd800])
                .collect::<Vec<_>>(),
        ));
        let alias = PathBuf::from(r"\\owned\".to_owned() + "\u{fffd}");
        for force in [false, true] {
            for (reviewed, current) in [
                (
                    PathBuf::from(r"\\owned\original"),
                    Ok(Some(r"\\owned\other".into())),
                ),
                (PathBuf::from(r"\\owned\original"), Ok(None)),
                (PathBuf::from(r"\\owned\original"), Err(NetError::new(5))),
                (alias.clone(), Ok(Some(native.clone()))),
            ] {
                let mut reads = 0;
                let error = disconnect_using(
                    'Z',
                    &reviewed,
                    force,
                    |_| {
                        reads += 1;
                        current.clone()
                    },
                    |_, _| panic!("A different, missing or unverified mapping was disconnected"),
                )
                .unwrap_err();
                assert_eq!(reads, 1);
                assert!(!files_open(&error));
            }
        }
        for remote in [r"C:\alias", "\\\\owned\\share\0alias"] {
            assert!(
                disconnect_using(
                    'Z',
                    Path::new(remote),
                    true,
                    |_| panic!("Invalid reviewed target reached WNet"),
                    |_, _| panic!("Invalid reviewed target was disconnected"),
                )
                .is_err()
            );
        }
    }

    #[test]
    fn disconnect_preserves_native_targets_flags_and_device_only_dispatch_order() {
        use std::{cell::RefCell, os::windows::ffi::OsStrExt};
        let suffix: Vec<_> = [0xd800, 46, 32].into_iter().collect();
        let native = PathBuf::from(OsString::from_wide(
            &r"\\owned\"
                .encode_utf16()
                .chain(suffix.iter().copied())
                .collect::<Vec<_>>(),
        ));
        let reviewed = PathBuf::from(OsString::from_wide(
            &r"\\?\UNC\owned\"
                .encode_utf16()
                .chain(suffix)
                .collect::<Vec<_>>(),
        ));
        assert!(native.as_os_str().encode_wide().any(|unit| unit == 0xd800));
        for force in [false, true] {
            let events = RefCell::new(Vec::new());
            let mut reads = 0;
            disconnect_using(
                'Z',
                &reviewed,
                force,
                |letter| {
                    assert_eq!(letter, 'Z');
                    reads += 1;
                    events.borrow_mut().push("read");
                    Ok((reads == 1).then(|| native.clone()))
                },
                |letter, requested_force| {
                    assert_eq!(letter, 'Z');
                    assert_eq!(requested_force, force);
                    events.borrow_mut().push("cancel");
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(reads, 2);
            assert_eq!(*events.borrow(), ["read", "cancel", "read"]);
        }
    }

    #[test]
    fn disconnect_requires_confirmed_absence_without_cancelling_a_remapped_target() {
        for after in [
            Ok(Some(PathBuf::from(r"\\owned\other"))),
            Ok(Some(PathBuf::from(r"\\owned\original"))),
            Err(NetError::new(ERROR_OPEN_FILES)),
        ] {
            let mut reads = 0;
            let mut cancellations = 0;
            let error = disconnect_using(
                'Z',
                Path::new(r"\\owned\original"),
                true,
                |_| {
                    reads += 1;
                    if reads == 1 {
                        Ok(Some(r"\\owned\original".into()))
                    } else {
                        after.clone()
                    }
                },
                |_, _| {
                    cancellations += 1;
                    Ok(())
                },
            )
            .unwrap_err();
            assert_eq!((reads, cancellations), (2, 1));
            assert!(error.message.contains("Windows accepted the disconnect"));
            assert!(!files_open(&error));
        }

        let mut reads = 0;
        let error = disconnect_using(
            'Z',
            Path::new(r"\\owned\original"),
            false,
            |_| {
                reads += 1;
                Ok(Some(r"\\owned\original".into()))
            },
            |_, force| {
                assert!(!force, "Force was enabled without a separate confirmation");
                Err(NetError::new(ERROR_OPEN_FILES))
            },
        )
        .unwrap_err();
        assert_eq!(reads, 1);
        assert!(files_open(&error));
    }

    #[test]
    fn mapping_reads_grow_within_bounds_and_preserve_native_remote_units() {
        let units: Vec<_> = r"\\owned\share\"
            .encode_utf16()
            .chain(std::iter::repeat_n(b'x' as u16, 300))
            .chain([0xd800, 46, 32, 0])
            .collect();
        let mut calls = 0;
        let remote = mapped_remote_using('z', |name, buffer, length| {
            assert_eq!(name, wide("Z:"));
            assert_eq!(*length as usize, buffer.len());
            calls += 1;
            if calls == 1 {
                *length = units.len() as u32;
                WIN32_ERROR(ERROR_MORE_DATA)
            } else {
                assert_eq!(buffer.len(), units.len());
                buffer.copy_from_slice(&units);
                WIN32_ERROR(0)
            }
        })
        .unwrap()
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(
            remote.as_os_str(),
            OsString::from_wide(&units[..units.len() - 1])
        );
    }

    #[test]
    fn mapping_reads_reject_malformed_oversized_and_unstable_provider_replies() {
        for case in 0..6 {
            let mut calls = 0;
            let error = mapped_remote_using('Z', |_, buffer, length| {
                calls += 1;
                match case {
                    0 => WIN32_ERROR(0),
                    1 => {
                        buffer[0] = 0;
                        WIN32_ERROR(0)
                    }
                    2 => {
                        *length = 0;
                        WIN32_ERROR(0)
                    }
                    3 => {
                        *length = 32_769;
                        WIN32_ERROR(ERROR_MORE_DATA)
                    }
                    4 => WIN32_ERROR(ERROR_MORE_DATA),
                    _ => {
                        *length += 1;
                        WIN32_ERROR(ERROR_MORE_DATA)
                    }
                }
            })
            .unwrap_err();
            assert_eq!(calls, if case == 5 { 4 } else { 1 });
            assert!(error.message.contains("cannot be verified"));
        }
        assert!(mapped_remote_using('?', |_, _, _| panic!("Invalid device reached WNet")).is_err());
        assert!(
            mapped_remote_using('Z', |_, _, _| WIN32_ERROR(ERROR_NOT_CONNECTED))
                .unwrap()
                .is_none()
        );
        for code in [1201, 5] {
            let error = mapped_remote_using('Z', |_, _, _| WIN32_ERROR(code)).unwrap_err();
            assert_eq!(error.code, code);
        }
    }

    #[test]
    fn missing_extended_error_details_cannot_report_success_as_the_failure() {
        let error = extended_error(WIN32_ERROR(1222), 0, &[]);
        assert_eq!(error.code, ERROR_EXTENDED_ERROR);
        assert!(error.message.contains("details couldn't be read"));
        let error = extended_error(WIN32_ERROR(0), 0, &[]);
        assert_eq!(error.code, ERROR_EXTENDED_ERROR);
        assert_ne!(error.message, message(0));
        let text: Vec<_> = "Acc\u{e8}s refus\u{e9}".encode_utf16().chain([0]).collect();
        let error = extended_error(WIN32_ERROR(0), 5, &text);
        assert!(error.needs_sign_in());
        assert_eq!(error.message, "Acc\u{e8}s refus\u{e9}");
    }

    #[test]
    fn selected_mapping_roots_retain_native_units_and_literal_spaces_in_native_arguments() {
        let native = PathBuf::from(OsString::from_wide(
            &r"\\?\UNC\owned\"
                .encode_utf16()
                .chain([0xd800, 46, 32])
                .collect::<Vec<_>>(),
        ));
        for selected in [native, PathBuf::from(r"\\owned\literal. ")] {
            let remote = remote_from_path(&selected).unwrap();
            assert_eq!(remote.as_os_str(), selected.as_os_str());
            let names = ConnectionNames::new(Some("Z:"), &remote).unwrap();
            assert_eq!(names.remote, wide(selected.as_os_str()));
            assert_eq!(names.local.unwrap(), wide("Z:"));
        }
    }

    #[test]
    fn mapping_root_parsing_keeps_typed_compatibility_and_rejects_nul_aliases() {
        assert_eq!(
            remote_from_input(r#"  "//owned/share/folder/"  "#).as_deref(),
            Some(r"\\owned\share\folder")
        );
        assert_eq!(
            remote_from_input(r"\\?\UNC\owned\share").as_deref(),
            Some(r"\\?\UNC\owned\share")
        );
        for input in [
            "\\\\owned\\share\0alias",
            "https://owned/folder\0alias",
            r"\\owned",
            r"C:\folder",
            "ftp://owned/share",
        ] {
            assert!(remote_from_path(Path::new(input)).is_none(), "{input:?}");
        }
    }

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
            Some(Path::new(r"\\nas\media"))
        );
        assert_eq!(
            connection_root(Path::new(r"\\nas")).as_deref(),
            Some(Path::new(r"\\nas\IPC$"))
        );
    }

    /// Needs an owned share: `LUCIS_ROVER_NETWORK_TEST_SHARE=\\server\share` whose root holds
    /// `lucis-share-probe.txt`. Maps and then disconnects a temporary, non-persistent letter.
    #[test]
    #[ignore = "maps a temporary drive letter; requires LUCIS_ROVER_NETWORK_TEST_SHARE"]
    fn live_share_lists_maps_reads_and_disconnects() {
        let remote = PathBuf::from(
            std::env::var_os("LUCIS_ROVER_NETWORK_TEST_SHARE")
                .expect("Set LUCIS_ROVER_NETWORK_TEST_SHARE to an owned \\\\server\\share"),
        );
        let root = connection_root(&remote.join("child")).unwrap();
        assert_eq!(root, remote);
        let text = remote.to_string_lossy().into_owned();
        let (server, name) = text
            .trim_start_matches('\\')
            .split_once('\\')
            .expect("\\\\server\\share");
        let listed = shares(server, &AtomicBool::new(false));
        assert!(listed.error.is_none(), "{:?}", listed.error);
        assert!(
            listed
                .items
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(name)),
            "{name} missing from {:?}",
            listed.items.iter().map(|s| &s.name).collect::<Vec<_>>()
        );
        let letter = *free_letters().last().expect("a free drive letter");
        map_drive(DialogParent::default(), letter, &remote, false, false).unwrap();
        let mapped = PathBuf::from(format!("{letter}:\\lucis-share-probe.txt"));
        let read = std::fs::read(&mapped);
        let result = disconnect(letter, &remote, false);
        assert_eq!(read.unwrap(), b"share probe");
        result.unwrap();
        assert!(!Path::new(&format!("{letter}:\\")).exists());
    }
}
