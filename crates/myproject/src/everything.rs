//! Client for a running Everything (voidtools) instance through its documented IPC interface
//! (the `WM_COPYDATA` "query 2" protocol from the public Everything SDK, `everything_ipc.h`).
//! Nothing of Everything is bundled or reverse engineered: when it isn't running, callers use
//! our own indexes instead.

use std::{
    cell::RefCell,
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use myproject_core::entry::Entry;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::DataExchange::COPYDATASTRUCT,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
            HWND_MESSAGE, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
            RegisterClassW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, TranslateMessage,
            WINDOW_EX_STYLE, WM_COPYDATA, WM_USER, WNDCLASSW, WS_OVERLAPPED,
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

/// Our private id for the reply `WM_COPYDATA`.
const REPLY_ID: usize = 0x4D50_4354;
const TIMEOUT: Duration = Duration::from_secs(20);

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
    .find_map(|c| unsafe { FindWindowW(c, PCWSTR::null()) }.ok())
    .filter(|h| !h.is_invalid())
}

fn ask(hwnd: HWND, what: usize) -> Option<usize> {
    let mut out = 0usize;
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

/// Everything's version and whether its database is ready, if it's running.
pub(crate) fn info() -> Option<Info> {
    let hwnd = window()?;
    let v = [GET_MAJOR_VERSION, GET_MINOR_VERSION, GET_REVISION].map(|q| ask(hwnd, q));
    let [Some(a), Some(b), Some(c)] = v else {
        return None;
    };
    Some(Info {
        version: format!("{a}.{b}.{c}"),
        db_loaded: ask(hwnd, IS_DB_LOADED).is_some_and(|r| r != 0),
    })
}

/// [`info`] for the UI thread: the last known answer, refreshed in the background every few
/// seconds so a busy Everything never stalls a frame.
pub(crate) fn status(ctx: &eframe::egui::Context) -> Option<Info> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<(Option<Instant>, bool, Option<Info>)> = Mutex::new((None, false, None));
    let mut c = CACHE.lock().unwrap();
    let stale = c.0.is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
    if stale && !c.1 {
        c.1 = true;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let i = info();
            let mut c = CACHE.lock().unwrap();
            *c = (Some(Instant::now()), false, i);
            ctx.request_repaint();
        });
    }
    ctx.request_repaint_after(Duration::from_secs(3));
    c.2.clone()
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

thread_local! {
    static REPLY: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && lparam.0 != 0 {
        let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
        if cds.dwData == REPLY_ID && !cds.lpData.is_null() {
            let data =
                unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
            REPLY.with(|r| *r.borrow_mut() = Some(data.to_vec()));
            return LRESULT(1);
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Runs `search` (Everything syntax) and returns up to `max` results sorted by name. Blocks
/// until Everything answers; call from a worker thread.
pub(crate) fn query(search: &str, flags: u32, max: u32) -> Result<Results, String> {
    let target = window().ok_or("Everything isn't running")?;
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: w!("myProjectEverythingReply"),
            ..Default::default()
        };
        // Fails harmlessly when the class already exists.
        RegisterClassW(&class);
        let reply = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("myProjectEverythingReply"),
            w!(""),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
        let result = run_query(target, reply, search, flags, max);
        let _ = DestroyWindow(reply);
        result
    }
}

unsafe fn run_query(
    target: HWND,
    reply: HWND,
    search: &str,
    flags: u32,
    max: u32,
) -> Result<Results, String> {
    REPLY.with(|r| *r.borrow_mut() = None);
    let request = REQ_NAME | REQ_PATH | REQ_SIZE | REQ_DATE_MODIFIED | REQ_ATTRIBUTES;
    let mut buf: Vec<u8> = Vec::new();
    for v in [
        reply.0 as usize as u32,
        REPLY_ID as u32,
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
        if let Some(data) = REPLY.with(|r| r.borrow_mut().take()) {
            return parse(&data, request);
        }
        if start.elapsed() > TIMEOUT {
            return Err("Everything didn't answer in time".into());
        }
        unsafe {
            MsgWaitForMultipleObjects(None, false, 100, QS_ALLINPUT);
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Decodes an `EVERYTHING_IPC_LIST2` reply.
fn parse(d: &[u8], request: u32) -> Result<Results, String> {
    let u32_at = |i: usize| -> Result<u32, String> {
        d.get(i..i + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "Truncated reply from Everything".to_owned())
    };
    let u64_at = |i: usize| -> Result<u64, String> {
        d.get(i..i + 8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "Truncated reply from Everything".to_owned())
    };
    let string_at = |i: &mut usize| -> Result<String, String> {
        let len = u32_at(*i)? as usize;
        *i += 4;
        let bytes = d
            .get(*i..*i + len * 2)
            .ok_or("Truncated reply from Everything")?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        // Each string is followed by its terminating NUL.
        *i += (len + 1) * 2;
        Ok(String::from_utf16_lossy(&units))
    };
    let total = u32_at(0)? as usize;
    let count = u32_at(4)? as usize;
    let got = u32_at(12)?;
    let mut hits = Vec::with_capacity(count);
    for k in 0..count {
        let item = 20 + k * 8;
        let flags = u32_at(item)?;
        let mut p = u32_at(item + 4)? as usize;
        let name = if got & REQ_NAME != 0 {
            string_at(&mut p)?
        } else {
            String::new()
        };
        let path = if got & REQ_PATH != 0 {
            string_at(&mut p)?
        } else {
            String::new()
        };
        let mut size = None;
        if got & REQ_SIZE != 0 {
            let v = u64_at(p)?;
            p += 8;
            size = (v != u64::MAX).then_some(v);
        }
        let mut modified = None;
        if got & REQ_DATE_MODIFIED != 0 {
            modified = filetime(u64_at(p)?);
            p += 8;
        }
        let mut attributes = 0;
        if got & REQ_ATTRIBUTES != 0 {
            attributes = u32_at(p)?;
        }
        let full = if flags & ITEM_DRIVE != 0 || path.is_empty() {
            let mut n = name.clone();
            if !n.ends_with('\\') {
                n.push('\\');
            }
            n
        } else {
            format!("{}\\{}", path.trim_end_matches('\\'), name)
        };
        hits.push(Hit {
            path: PathBuf::from(full),
            is_dir: flags & (ITEM_FOLDER | ITEM_DRIVE) != 0,
            size,
            modified,
            attributes,
        });
    }
    let _ = request;
    Ok(Results { total, hits })
}

fn filetime(ft: u64) -> Option<SystemTime> {
    const EPOCH_DIFF: u64 = 116_444_736_000_000_000;
    if ft == u64::MAX || ft < EPOCH_DIFF {
        return None;
    }
    let t = ft - EPOCH_DIFF;
    Some(UNIX_EPOCH + Duration::new(t / 10_000_000, (t % 10_000_000) as u32 * 100))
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
        let r = parse(&d, req).unwrap();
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

    /// Needs a running Everything: `cargo test -- --ignored live_everything --nocapture`.
    #[test]
    #[ignore]
    fn live_everything() {
        println!("{:?}", info());
        let q = std::env::var("EVQ").unwrap_or("ext:toml myproject".into());
        let r = query(&q, 0, 5).unwrap();
        println!("total {} {:#?}", r.total, r.hits);
        assert!(!r.hits.is_empty());
    }
}
