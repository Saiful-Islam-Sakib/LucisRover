//! Client for a running Everything (voidtools) instance through its documented IPC interface
//! (the `WM_COPYDATA` "query 2" protocol from the public Everything SDK, `everything_ipc.h`).
//! Nothing of Everything is bundled or reverse engineered: when it isn't running, callers use
//! our own indexes instead.

use std::{
    cell::Cell,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use lucis_rover_core::entry::Entry;
use windows::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT,
            WAIT_FAILED, WPARAM,
        },
        System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
            GetClassInfoW, HWND_MESSAGE, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
            QS_ALLINPUT, RegisterClassW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW,
            TranslateMessage, WINDOW_EX_STYLE, WM_COPYDATA, WM_QUIT, WM_USER, WNDCLASSW,
            WS_OVERLAPPED,
        },
    },
    core::{PCWSTR, w},
};

const IPC: u32 = WM_USER;
const GET_MAJOR_VERSION: usize = 0;
const GET_MINOR_VERSION: usize = 1;
const GET_REVISION: usize = 2;
const IS_DB_LOADED: usize = 401;
const COPYDATA_QUERY2W: usize = 18;

const REQ_NAME: u32 = 0x1;
const REQ_PATH: u32 = 0x2;
const REQ_SIZE: u32 = 0x10;
const REQ_DATE_MODIFIED: u32 = 0x40;
const REQ_ATTRIBUTES: u32 = 0x100;
const SORT_NAME_ASCENDING: u32 = 1;
const ITEM_FOLDER: u32 = 0x1;
const ITEM_DRIVE: u32 = 0x2;

static NEXT_REPLY_ID: AtomicU32 = AtomicU32::new(0x4D50_4354);
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESULTS: usize = 1_000;
const MAX_REPLY_BYTES: usize = 64 * 1024 * 1024;
const MAX_UTF16: usize = 32_767;

/// What a running Everything reports about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Info {
    pub version: String,
    pub db_loaded: bool,
}

fn window() -> Option<HWND> {
    // 1.4 and the 1.5 alpha (which runs as instance "1.5a" by default).
    [
        w!("EVERYTHING_TASKBAR_NOTIFICATION"),
        w!("EVERYTHING_TASKBAR_NOTIFICATION_(1.5a)"),
    ]
    .into_iter()
    .find_map(|c| {
        // SAFETY: Both class names are static terminated strings; no result buffer is supplied.
        unsafe { FindWindowW(c, PCWSTR::null()) }.ok()
    })
    .filter(|h| !h.is_invalid())
}

fn ask(hwnd: HWND, what: usize) -> Option<usize> {
    let mut out = 0usize;
    // SAFETY: This synchronous read-only IPC supplies no borrowed payload and retains its
    // output location until the bounded native call returns.
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            IPC,
            WPARAM(what),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            1000,
            Some(&mut out),
        )
    };
    (ok.0 != 0).then_some(out)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadStatus {
    Ready(Option<Info>),
    Cancelled,
}

/// Read-only status IPC; call only from an owned worker.
pub(crate) fn read_status(cancel: &AtomicBool) -> Result<ReadStatus, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(ReadStatus::Cancelled);
    }
    let Some(hwnd) = window() else {
        return Ok(ReadStatus::Ready(None));
    };
    inspect_status(cancel, |query| ask(hwnd, query))
}

fn inspect_status(
    cancel: &AtomicBool,
    mut read: impl FnMut(usize) -> Option<usize>,
) -> Result<ReadStatus, String> {
    let queries = [
        (GET_MAJOR_VERSION, "major version"),
        (GET_MINOR_VERSION, "minor version"),
        (GET_REVISION, "revision"),
        (IS_DB_LOADED, "database status"),
    ];
    let mut values = [0; 4];
    for (index, (query, label)) in queries.into_iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Ok(ReadStatus::Cancelled);
        }
        values[index] = read(query).ok_or_else(|| {
            format!("Everything didn't answer its {label} request (timed out or unavailable)")
        })?;
        if cancel.load(Ordering::Acquire) {
            return Ok(ReadStatus::Cancelled);
        }
    }
    let [major, minor, revision, loaded] = values;
    Ok(ReadStatus::Ready(Some(Info {
        version: format!("{major}.{minor}.{revision}"),
        db_loaded: loaded != 0,
    })))
}

#[cfg(test)]
mod status_tests {
    use super::*;
    use lucis_rover_core::tasks::CancelToken;

    #[test]
    fn cancelled_requests_stop_before_status_or_query_dispatch() {
        let cancel = AtomicBool::new(true);
        assert_eq!(read_status(&cancel).unwrap(), ReadStatus::Cancelled);
        assert!(matches!(
            query("owned cancelled query", 0, 1, &cancel),
            Ok(QueryStatus::Cancelled)
        ));
    }

    #[test]
    fn missing_database_reply_is_not_reported_as_loading() {
        let result = inspect_status(&AtomicBool::new(false), |query| {
            (query != IS_DB_LOADED).then_some(1)
        });
        assert!(result.unwrap_err().contains("database status"));
        let result = inspect_status(&AtomicBool::new(false), |query| {
            Some(usize::from(query != IS_DB_LOADED))
        });
        let ReadStatus::Ready(Some(info)) = result.unwrap() else {
            panic!("A genuine loading server was not returned");
        };
        assert!(!info.db_loaded);
    }

    #[test]
    fn cancellation_between_replies_stops_more_ipc_but_keeps_known_failures() {
        let cancel = CancelToken::default();
        let mut calls = 0;
        let result = inspect_status(cancel.flag(), |_| {
            calls += 1;
            cancel.cancel();
            Some(1)
        });
        assert_eq!(result.unwrap(), ReadStatus::Cancelled);
        assert_eq!(calls, 1);
        let cancel = CancelToken::default();
        let result = inspect_status(cancel.flag(), |_| {
            cancel.cancel();
            None
        });
        assert!(result.unwrap_err().contains("major version"));
    }
}

/// One result.
#[derive(Clone, Debug)]
pub(crate) struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub attributes: u32,
}

impl Hit {
    pub fn entry(&self) -> Entry {
        let name = self
            .path
            .file_name()
            .map(OsString::from)
            .unwrap_or_else(|| self.path.as_os_str().to_owned());
        let display_name = name.to_string_lossy().into_owned();
        let a = self.attributes;
        Entry {
            sort_name: display_name.to_lowercase(),
            extension: if self.is_dir {
                String::new()
            } else {
                Path::new(&name)
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default()
            },
            display_name,
            path: self.path.clone(),
            is_dir: self.is_dir,
            is_link: a & 0x400 != 0,
            hidden: a & 0x2 != 0,
            system: a & 0x4 != 0,
            readonly: a & 0x1 != 0,
            encrypted: a & 0x4000 != 0,
            compressed: a & 0x800 != 0,
            size: if self.is_dir { None } else { self.size },
            modified: self.modified,
            name,
        }
    }
}

/// Results of one query.
#[derive(Debug)]
pub(crate) struct Results {
    pub total: usize,
    pub hits: Vec<Hit>,
}

#[derive(Debug)]
pub(crate) enum QueryStatus {
    Ready(Results),
    Cancelled,
}

struct Reply {
    window: HWND,
    id: u32,
    data: Option<Result<Vec<u8>, String>>,
}

thread_local! {
    static REPLY: Cell<Option<Reply>> = const { Cell::new(None) };
}

struct ReplyGuard(u32);

impl ReplyGuard {
    fn install(window: HWND, id: u32) -> Result<Self, String> {
        REPLY.with(|slot| {
            if let Some(previous) = slot.take() {
                slot.set(Some(previous));
                return Err("An Everything query is already active on this thread.".into());
            }
            slot.set(Some(Reply {
                window,
                id,
                data: None,
            }));
            Ok(Self(id))
        })
    }

    fn take(&self) -> Result<Option<Vec<u8>>, String> {
        REPLY.with(|slot| {
            let Some(mut reply) = slot.take() else {
                return Err("The Everything reply owner is unavailable.".into());
            };
            let result = if reply.id == self.0 {
                reply.data.take().transpose()
            } else {
                Err("The Everything reply belongs to a different query.".into())
            };
            slot.set(Some(reply));
            result
        })
    }
}

impl Drop for ReplyGuard {
    fn drop(&mut self) {
        REPLY.with(|slot| {
            if let Some(reply) = slot.take()
                && reply.id != self.0
            {
                slot.set(Some(reply));
            }
        });
    }
}

struct ReplyWindow(Option<HWND>);

impl ReplyWindow {
    fn create() -> Result<Self, String> {
        // SAFETY: The current executable module is borrowed for the process lifetime.
        let module = unsafe { GetModuleHandleW(None) }
            .map_err(|error| format!("Couldn't inspect the reply-window module: {error}"))?;
        let instance = HINSTANCE(module.0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: w!("LucisRoverEverythingReply"),
            hInstance: instance,
            ..Default::default()
        };
        // SAFETY: The class name and callback are process-lived; this registers no user data.
        if unsafe { RegisterClassW(&class) } == 0 {
            // SAFETY: Read immediately after the failed registration.
            if unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!(
                    "Couldn't register the Everything reply window: {}",
                    windows::core::Error::from_thread()
                ));
            }
            let mut existing = WNDCLASSW::default();
            // SAFETY: The fixed class name and writable class description are valid.
            unsafe { GetClassInfoW(Some(instance), class.lpszClassName, &mut existing) }
                .map_err(|error| format!("Couldn't inspect the Everything reply class: {error}"))?;
            if !existing.lpfnWndProc.is_some_and(|callback| {
                std::ptr::fn_addr_eq(
                    callback,
                    wndproc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                )
            }) {
                return Err("The Everything reply window class has a different callback.".into());
            }
        }
        // SAFETY: The registered callback is process-lived; the message-only window has no
        // borrowed creation data and is owned/destroyed on this same worker thread.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.lpszClassName,
                w!(""),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|error| format!("Couldn't create the Everything reply window: {error}"))?;
        Ok(Self(Some(window)))
    }

    fn close(&mut self) -> Result<(), String> {
        if let Some(window) = self.0 {
            // SAFETY: This guard owns the worker-thread window; successful destruction clears it.
            unsafe { DestroyWindow(window) }.map_err(|error| {
                format!("Couldn't destroy the Everything reply window: {error}")
            })?;
            self.0 = None;
        }
        Ok(())
    }
}

impl Drop for ReplyWindow {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            eprintln!("{error}");
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && lparam.0 != 0 {
        return REPLY
            .try_with(|slot| {
                let Some(mut reply) = slot.take() else {
                    return LRESULT(0);
                };
                let result = if reply.window == hwnd {
                    // SAFETY: Windows supplies the COPYDATASTRUCT for this synchronous message.
                    let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
                    if cds.dwData == reply.id as usize && reply.data.is_none() {
                        reply.data = Some(contain_reply(|| {
                            let len = cds.cbData as usize;
                            if !(20..=MAX_REPLY_BYTES).contains(&len) {
                                return Err(
                                    "Everything reply exceeds the frame limit or is truncated."
                                        .into(),
                                );
                            }
                            if cds.lpData.is_null() {
                                return Err("Everything returned a null reply buffer.".into());
                            }
                            let mut bytes = Vec::new();
                            bytes.try_reserve_exact(len).map_err(|error| {
                                format!("Couldn't reserve the bounded Everything reply: {error}")
                            })?;
                            // SAFETY: WM_COPYDATA retains this many readable bytes until the
                            // synchronous callback returns. The length was bounded before slicing.
                            let data =
                                unsafe { std::slice::from_raw_parts(cds.lpData.cast::<u8>(), len) };
                            bytes.extend_from_slice(data);
                            Ok(bytes)
                        }));
                        LRESULT(1)
                    } else {
                        LRESULT(0)
                    }
                } else {
                    LRESULT(0)
                };
                slot.set(Some(reply));
                result
            })
            .unwrap_or(LRESULT(0));
    }
    // SAFETY: Unhandled messages retain their original native parameters and default routing.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn contain_reply(copy: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    match catch_unwind(AssertUnwindSafe(copy)) {
        Ok(result) => result,
        Err(payload) => Err(format!(
            "Everything reply callback panicked: {}",
            lucis_rover_core::tasks::panic_message(payload)
        )),
    }
}

/// Runs `search` (Everything syntax) and returns up to `max` results sorted by name. Blocks
/// until Everything answers; call from a worker thread.
pub(crate) fn query(
    search: &str,
    flags: u32,
    max: u32,
    cancel: &AtomicBool,
) -> Result<QueryStatus, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(QueryStatus::Cancelled);
    }
    if max as usize > MAX_RESULTS {
        return Err(format!(
            "Everything queries are limited to {MAX_RESULTS} results."
        ));
    }
    if search.contains('\0') {
        return Err("An Everything query contains a null character.".into());
    }
    if search.encode_utf16().take(MAX_UTF16 + 1).count() > MAX_UTF16 {
        return Err("The Everything query exceeds the UTF-16 length limit.".into());
    }
    let target = window().ok_or("Everything isn't running")?;
    let id = NEXT_REPLY_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| "Everything reply identifiers are exhausted; restart the application.")?;
    let mut window = ReplyWindow::create()?;
    let reply = window
        .0
        .ok_or("The Everything reply window is unavailable.")?;
    let guard = ReplyGuard::install(reply, id)?;
    let result = run_query(target, reply, &guard, search, flags, max, cancel);
    drop(guard);
    match (result, window.close()) {
        (Ok(result), Ok(())) => Ok(result),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}\n{cleanup}")),
    }
}

fn run_query(
    target: HWND,
    reply: HWND,
    guard: &ReplyGuard,
    search: &str,
    flags: u32,
    max: u32,
    cancel: &AtomicBool,
) -> Result<QueryStatus, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(QueryStatus::Cancelled);
    }
    let request = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
    let mut buf: Vec<u8> = Vec::new();
    for v in [
        reply.0 as usize as u32,
        guard.0,
        flags,
        0,
        max,
        request,
        SORT_NAME_ASCENDING,
    ] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    for u in search.encode_utf16().chain([0]) {
        buf.extend_from_slice(&u.to_le_bytes());
    }
    let cds = COPYDATASTRUCT {
        dwData: COPYDATA_QUERY2W,
        cbData: buf.len() as u32,
        lpData: buf.as_mut_ptr().cast(),
    };
    let mut accepted = 0usize;
    // SAFETY: The synchronous message retains its frame/buffer; the worker owns the
    // reply window through completion/cancellation and accepts only its unique reply ID.
    let sent = unsafe {
        SendMessageTimeoutW(
            target,
            WM_COPYDATA,
            WPARAM(reply.0 as usize),
            LPARAM(&cds as *const _ as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            5000,
            Some(&mut accepted),
        )
    };
    if sent.0 == 0 || accepted == 0 {
        return Err("Everything didn't accept the query".into());
    }
    let start = Instant::now();
    loop {
        if let Some(data) = guard.take()? {
            return parse(&data, request, max as usize).map(QueryStatus::Ready);
        }
        if cancel.load(Ordering::Acquire) {
            return Ok(QueryStatus::Cancelled);
        }
        if start.elapsed() > TIMEOUT {
            return Err("Everything didn't answer in time".into());
        }
        // SAFETY: No borrowed wait handles are supplied; the bounded wait pumps this
        // worker's reply window only, without consuming unrelated window messages.
        unsafe {
            if MsgWaitForMultipleObjects(None, false, 100, QS_ALLINPUT) == WAIT_FAILED {
                return Err(format!(
                    "Couldn't wait for the Everything reply: {}",
                    windows::core::Error::from_thread()
                ));
            }
            let mut msg = MSG::default();
            for _ in 0..64 {
                if cancel.load(Ordering::Acquire) {
                    return Ok(QueryStatus::Cancelled);
                }
                if !PeekMessageW(&mut msg, Some(reply), 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                if msg.message == WM_QUIT {
                    return Err("The Everything reply thread was asked to quit.".into());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Decodes an `EVERYTHING_IPC_LIST2` reply.
fn parse(d: &[u8], request: u32, max: usize) -> Result<Results, String> {
    if d.len() > MAX_REPLY_BYTES || max > MAX_RESULTS {
        return Err("Everything reply exceeds the frame/result limit.".into());
    }
    let mut header = Cursor {
        data: d,
        position: 0,
    };
    let total = header.u32()? as usize;
    let count = header.u32()? as usize;
    let offset = header.u32()?;
    let got = header.u32()?;
    let _sort = header.u32()?;
    let known = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
    if count > max
        || count > total
        || offset != 0
        || got != request
        || got & (REQ_NAME | REQ_PATH) != REQ_NAME | REQ_PATH
        || got & !known != 0
    {
        return Err(
            "Everything returned inconsistent counts, scope offset, or requested fields.".into(),
        );
    }
    let items_end = count
        .checked_mul(8)
        .and_then(|bytes| bytes.checked_add(20))
        .filter(|&end| end <= d.len())
        .ok_or("Truncated Everything item table.")?;
    let mut hits = Vec::new();
    hits.try_reserve_exact(count)
        .map_err(|error| format!("Couldn't reserve bounded Everything results: {error}"))?;
    for k in 0..count {
        let mut item = Cursor {
            data: d,
            position: 20 + k * 8,
        };
        let flags = item.u32()?;
        let position = item.u32()? as usize;
        if flags & !(ITEM_FOLDER | ITEM_DRIVE) != 0 || position < items_end || position >= d.len() {
            return Err("Everything returned invalid item flags or a data offset.".into());
        }
        let mut item = Cursor { data: d, position };
        let name = item.text()?;
        let directory = item.text()?;
        let mut size = None;
        if got & REQ_SIZE != 0 {
            let v = item.u64()?;
            size = (v != u64::MAX).then_some(v);
        }
        let mut modified = None;
        if got & REQ_DATE_MODIFIED != 0 {
            modified = filetime(item.u64()?);
        }
        let mut attributes = 0;
        if got & REQ_ATTRIBUTES != 0 {
            attributes = item.u32()?;
        }
        let path = if flags & ITEM_DRIVE != 0 || directory.is_empty() {
            let mut root = name;
            if root.encode_wide().last() != Some(b'\\' as u16) {
                root.push("\\");
            }
            PathBuf::from(root)
        } else {
            if name.is_empty()
                || name == "."
                || name == ".."
                || name.encode_wide().any(|unit| matches!(unit, 47 | 58 | 92))
            {
                return Err("Everything returned an invalid native file-name component.".into());
            }
            PathBuf::from(directory).join(name)
        };
        if !path.is_absolute()
            || path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
            || path.as_os_str().encode_wide().count() > MAX_UTF16
        {
            return Err("Everything returned an invalid or overlong absolute path.".into());
        }
        hits.push(Hit {
            path,
            is_dir: flags & (ITEM_FOLDER | ITEM_DRIVE) != 0,
            size,
            modified,
            attributes,
        });
    }
    Ok(Results { total, hits })
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let end = self
            .position
            .checked_add(N)
            .ok_or("Everything field offset overflow.")?;
        let bytes = self
            .data
            .get(self.position..end)
            .ok_or("Truncated reply from Everything.")?;
        self.position = end;
        bytes
            .try_into()
            .map_err(|_| "Invalid Everything field width.".into())
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }

    fn text(&mut self) -> Result<OsString, String> {
        let length = self.u32()? as usize;
        let end = length
            .checked_add(1)
            .and_then(|units| units.checked_mul(2))
            .and_then(|bytes| bytes.checked_add(self.position))
            .filter(|&end| length <= MAX_UTF16 && end <= self.data.len())
            .ok_or("Truncated or overlong Everything string.")?;
        let units: Vec<u16> = self.data[self.position..end]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| u16::from_le_bytes(unit))
            .collect();
        self.position = end;
        let Some((&0, text)) = units.split_last() else {
            return Err("Everything returned an unterminated UTF-16 string.".into());
        };
        if text.contains(&0) {
            return Err("Everything returned an embedded null in a native path.".into());
        }
        Ok(OsString::from_wide(text))
    }
}

fn filetime(ft: u64) -> Option<SystemTime> {
    const EPOCH_DIFF: u64 = 116_444_736_000_000_000;
    if ft == u64::MAX {
        return None;
    }
    let ticks = ft.abs_diff(EPOCH_DIFF);
    let duration = Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100);
    if ft >= EPOCH_DIFF {
        UNIX_EPOCH.checked_add(duration)
    } else {
        UNIX_EPOCH.checked_sub(duration)
    }
}

/// Quotes a folder for an Everything path filter (`"C:\x y\"`), so results stay below it.
pub(crate) fn scope(folder: &Path) -> String {
    let mut s = crate::index_svc::index_path(folder);
    s.push('\\');
    format!("\"{}\"", s.replace('"', ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;

    fn native_reply(name: &[u16]) -> Vec<u8> {
        let request = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
        let mut data = Vec::new();
        for value in [1u32, 1, 0, request, SORT_NAME_ASCENDING, 0, 28] {
            data.extend(value.to_le_bytes());
        }
        data.extend((name.len() as u32).to_le_bytes());
        for unit in name.iter().copied().chain([0]) {
            data.extend(unit.to_le_bytes());
        }
        s(&mut data, r"C:\owned");
        data.extend(42u64.to_le_bytes());
        data.extend(u64::MAX.to_le_bytes());
        data.extend(0x20u32.to_le_bytes());
        data
    }

    #[test]
    fn list2_preserves_native_utf16_instead_of_selecting_a_display_alias() {
        let name = [0xd800, b'.' as u16, b't' as u16, b'x' as u16, b't' as u16];
        let request = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
        let reply = parse(&native_reply(&name), request, 1).unwrap();
        assert_eq!(
            reply.hits[0].path,
            Path::new(r"C:\owned").join(OsString::from_wide(&name))
        );
    }

    #[test]
    fn list2_rejects_incomplete_ambiguous_or_inconsistent_frames() {
        let request = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
        let data = native_reply(&[b'x' as u16]);
        let mut missing_terminator = data.clone();
        missing_terminator[34..36].copy_from_slice(&1u16.to_le_bytes());
        let mut embedded_null = data.clone();
        embedded_null[32..34].copy_from_slice(&0u16.to_le_bytes());
        let mut missing_fields = data.clone();
        missing_fields[12..16].copy_from_slice(&(REQ_NAME | REQ_PATH).to_le_bytes());
        let mut inconsistent_count = data.clone();
        inconsistent_count[0..4].copy_from_slice(&0u32.to_le_bytes());
        let mut unbounded_count = data.clone();
        unbounded_count[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut bad_offset = data.clone();
        bad_offset[24..28].copy_from_slice(&20u32.to_le_bytes());
        let mut unbounded_length = data;
        unbounded_length[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut incomplete_header = Vec::new();
        for value in [0u32, 0, 0, request] {
            incomplete_header.extend(value.to_le_bytes());
        }
        for (case, frame) in [
            ("missing string terminator", missing_terminator),
            ("embedded null", embedded_null),
            ("missing requested fields", missing_fields),
            ("inconsistent result count", inconsistent_count),
            ("unbounded allocation count", unbounded_count),
            ("data overlapping its item table", bad_offset),
            ("unbounded string length", unbounded_length),
            ("incomplete fixed header", incomplete_header),
        ] {
            assert!(parse(&frame, request, 1).is_err(), "{case}");
        }
    }

    #[test]
    fn list2_filetimes_before_the_unix_epoch_remain_real_dates() {
        assert_eq!(
            filetime(116_444_736_000_000_000 - 10_000_000),
            UNIX_EPOCH.checked_sub(Duration::from_secs(1))
        );
    }

    #[test]
    fn query_input_bounds_fail_before_native_discovery_or_dispatch() {
        let cancel = AtomicBool::new(false);
        for (text, max, expected) in [
            ("owned\0query".to_owned(), 1, "null character"),
            ("x".repeat(MAX_UTF16 + 1), 1, "UTF-16 length"),
            ("owned query".to_owned(), MAX_RESULTS as u32 + 1, "limited"),
        ] {
            assert!(
                query(&text, 0, max, &cancel)
                    .unwrap_err()
                    .contains(expected)
            );
        }
        let request = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
        assert!(parse(&native_reply(&[b'x' as u16]), request, 0).is_err());
    }

    #[test]
    fn reply_correlation_keeps_stale_windows_ids_and_duplicate_frames_out() {
        let mut first = ReplyWindow::create().unwrap();
        let mut second = ReplyWindow::create().unwrap();
        let window = first.0.unwrap();
        let other = second.0.unwrap();
        let guard = ReplyGuard::install(window, 51).unwrap();
        assert!(ReplyGuard::install(other, 52).is_err());
        let mut bytes = native_reply(&[b'x' as u16]);
        let mut frame = COPYDATASTRUCT {
            dwData: 50,
            cbData: bytes.len() as u32,
            lpData: bytes.as_mut_ptr().cast(),
        };
        let deliver = |receiver, frame: &COPYDATASTRUCT| {
            // SAFETY: The direct callback receives a live descriptor and complete owned bytes.
            unsafe {
                wndproc(
                    receiver,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(frame as *const _ as isize),
                )
            }
        };
        assert_eq!(deliver(window, &frame), LRESULT(0));
        assert!(guard.take().unwrap().is_none());
        frame.dwData = 51;
        assert_eq!(deliver(other, &frame), LRESULT(0));
        assert!(guard.take().unwrap().is_none());
        // SAFETY: Both the descriptor and its complete owned payload remain valid throughout
        // this synchronous delivery to our actual message-only window.
        let delivered = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                window,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(LPARAM(&frame as *const _ as isize)),
            )
        };
        assert_eq!(delivered, LRESULT(1));
        frame.cbData = 0;
        assert_eq!(deliver(window, &frame), LRESULT(0));
        assert_eq!(guard.take().unwrap().unwrap(), bytes);
        drop(guard);
        let next = ReplyGuard::install(window, 52).unwrap();
        frame.cbData = bytes.len() as u32;
        assert_eq!(deliver(window, &frame), LRESULT(0));
        assert!(next.take().unwrap().is_none());
        drop(next);
        second.close().unwrap();
        first.close().unwrap();
    }

    #[test]
    fn oversized_callback_frames_and_copy_panics_are_explicit_without_reading_payloads() {
        let mut window = ReplyWindow::create().unwrap();
        let receiver = window.0.unwrap();
        let guard = ReplyGuard::install(receiver, 53).unwrap();
        let frame = COPYDATASTRUCT {
            dwData: 53,
            cbData: MAX_REPLY_BYTES as u32 + 1,
            lpData: std::ptr::dangling_mut::<u8>().cast(),
        };
        // SAFETY: The live descriptor is read, but its over-limit payload must be rejected
        // before slicing/dereferencing it. No OS marshalling is invoked by this direct call.
        assert_eq!(
            unsafe {
                wndproc(
                    receiver,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(&frame as *const _ as isize),
                )
            },
            LRESULT(1)
        );
        assert!(guard.take().unwrap_err().contains("frame limit"));
        assert!(
            contain_reply(|| panic!("owned copy panic"))
                .unwrap_err()
                .contains("owned copy panic")
        );
        drop(guard);
        window.close().unwrap();
    }

    fn s(out: &mut Vec<u8>, v: &str) {
        let u: Vec<u16> = v.encode_utf16().collect();
        out.extend((u.len() as u32).to_le_bytes());
        for c in u.iter().chain([&0]) {
            out.extend(c.to_le_bytes());
        }
    }

    #[test]
    fn parses_a_list2_reply() {
        let req = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
        let mut d = Vec::new();
        for v in [5u32, 2, 0, req, SORT_NAME_ASCENDING] {
            d.extend(v.to_le_bytes());
        }
        let items_end = 20 + 2 * 8;
        let mut data = Vec::new();
        let first = items_end + data.len();
        s(&mut data, "notes.txt");
        s(&mut data, r"C:\Docs");
        data.extend(42u64.to_le_bytes());
        data.extend((116_444_736_000_000_000u64 + 10_000_000).to_le_bytes());
        data.extend(0x20u32.to_le_bytes());
        let second = items_end + data.len();
        s(&mut data, "Sub");
        s(&mut data, r"C:\Docs");
        data.extend(u64::MAX.to_le_bytes());
        data.extend(u64::MAX.to_le_bytes());
        data.extend(0x12u32.to_le_bytes());
        for (flags, off) in [(0u32, first), (ITEM_FOLDER, second)] {
            d.extend(flags.to_le_bytes());
            d.extend((off as u32).to_le_bytes());
        }
        d.extend(data);
        let r = parse(&d, req, 2).unwrap();
        assert_eq!(r.total, 5);
        assert_eq!(r.hits[0].path, PathBuf::from(r"C:\Docs\notes.txt"));
        assert_eq!(r.hits[0].size, Some(42));
        assert_eq!(
            r.hits[0].modified,
            Some(UNIX_EPOCH + Duration::from_secs(1))
        );
        let e = r.hits[1].entry();
        assert!(e.is_dir && e.hidden && e.size.is_none());
        assert_eq!(e.display_name, "Sub");
    }

    /// Needs Everything and an explicitly supplied, nonempty owned indexed folder.
    #[test]
    #[ignore]
    fn live_everything() {
        let root = std::env::var_os("LUCIS_ROVER_EVERYTHING_TEST_ROOT")
            .map(PathBuf::from)
            .expect("Set LUCIS_ROVER_EVERYTHING_TEST_ROOT to an owned indexed fixture folder");
        let cancel = AtomicBool::new(false);
        println!("{:?}", read_status(&cancel));
        let q = scope(&root);
        let QueryStatus::Ready(r) = query(&q, 0, 5, &cancel).unwrap() else {
            panic!("Live query was cancelled");
        };
        println!("total {} {:#?}", r.total, r.hits);
        assert!(!r.hits.is_empty());
    }
}
