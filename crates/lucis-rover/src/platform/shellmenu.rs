//! The native Windows shell context menu ("Show more options") and shell verbs such as
//! Properties. A dedicated STA thread owns a hidden window: the menu's modal loop runs there, and
//! the window forwards owner-draw and submenu messages so Send to, Open with and New populate.
//! Verbs we implement ourselves (cut, copy, paste, delete, rename, new folder, opening folders)
//! are handed back to the app so they keep undo and the in-app UI.

use std::{
    cell::{Cell, RefCell},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{Receiver, Sender, TryRecvError},
    },
};

use crate::platform::wstr::wide;
use lucis_rover_core::tasks::{CancelToken, Wake, panic_message};
use windows::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT,
            WAIT_FAILED, WPARAM,
        },
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::{
            Com::CoTaskMemFree,
            Threading::{CreateEventW, SetEvent},
        },
        UI::{
            Shell::{
                BHID_SFViewObject, CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL,
                CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, Common::ITEMIDLIST,
                GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, ILFindLastID, IShellFolder,
                IShellItem, SEE_MASK_NOASYNC, SHBindToParent, SHCreateItemFromParsingName,
                SHGetDesktopFolder, SHParseDisplayName,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
                DispatchMessageW, GA_ROOT, GetAncestor, GetCursorPos, HMENU, MSG,
                MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
                PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassW, SW_SHOWNORMAL,
                SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
                TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_DRAWITEM, WM_INITMENUPOPUP,
                WM_MEASUREITEM, WM_MENUCHAR, WM_MOUSEMOVE, WM_NULL, WM_QUIT, WNDCLASSW, WS_POPUP,
                WindowFromPoint,
            },
        },
    },
    core::{Interface, PCSTR, PCWSTR, PSTR, w},
};

use crate::commands::Cmd;

const FIRST_ID: u32 = 1;
const LAST_ID: u32 = 0x7FFF;
const CMIC_MASK_UNICODE: u32 = 0x4000;
const CMIC_MASK_NOASYNC: u32 = SEE_MASK_NOASYNC;
const ERROR_CANCELLED: i32 = 0x8007_04C7_u32 as i32;

static DARK_MENUS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Makes native popup menus (the Windows "Show more options" menu) follow the app theme.
pub fn set_dark(dark: bool) {
    DARK_MENUS.store(dark, Ordering::Relaxed);
}

/// Applies the theme to Win32 menus through uxtheme's undocumented but stable
/// `SetPreferredAppMode` (ordinal 135) and `FlushMenuThemes` (136), as Explorer does.
fn apply_menu_theme() {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    type SetMode = unsafe extern "system" fn(i32) -> i32;
    type Flush = unsafe extern "system" fn();
    // SAFETY: uxtheme stays loaded for the process; the ordinals have had these signatures
    // since Windows 10 1903 and are looked up, so older systems just skip theming.
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        let (Some(set), Some(flush)) = (
            GetProcAddress(ux, PCSTR(135 as *const u8)),
            GetProcAddress(ux, PCSTR(136 as *const u8)),
        ) else {
            return;
        };
        let set: SetMode = std::mem::transmute(set);
        let flush: Flush = std::mem::transmute(flush);
        // 2 = ForceDark, 3 = ForceLight.
        set(if DARK_MENUS.load(Ordering::Relaxed) {
            2
        } else {
            3
        });
        flush();
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Items, in one folder or spread over several (e.g. search results).
    Items(Vec<PathBuf>),
    /// The folder background: New ▸, Paste, Properties of the folder itself, ...
    Background(PathBuf),
}

pub enum Request {
    Menu {
        target: Target,
        origin: Option<PathBuf>,
        extended: bool,
        /// Client-area pixels of the main window; `None` opens at the mouse pointer.
        at: Option<(i32, i32)>,
    },
    Verb {
        target: Target,
        verb: &'static str,
    },
    #[cfg(test)]
    Probe(Box<dyn FnOnce() -> Result<(), String> + Send>),
}

/// What the shell menu asked the app to do instead of running a shell verb.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Run {
        command: Cmd,
        target: Target,
        origin: Option<PathBuf>,
    },
    OpenFolder(PathBuf),
}

pub(crate) enum Work {
    Request(u64, Request),
    Stop,
}

pub(crate) enum Event {
    Started(u64),
    Returned(u64, Result<(), String>),
    Reply(Reply),
    NudgePointer(isize),
}

#[derive(Clone)]
pub(crate) struct Signal(Arc<OwnedHandle>);

impl Signal {
    pub(crate) fn new() -> Result<Self, String> {
        // SAFETY: The unnamed auto-reset event is private to this owner and its worker.
        let handle = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|error| format!("Couldn't create the native shell wake event: {error}"))?;
        // SAFETY: The successful call returned one owned, non-null event handle.
        Ok(Self(Arc::new(unsafe {
            OwnedHandle::from_raw_handle(handle.0)
        })))
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    pub(crate) fn notify(&self) -> Result<(), String> {
        // SAFETY: The Arc keeps this event alive across notification and worker teardown.
        unsafe { SetEvent(self.handle()) }
            .map_err(|error| format!("Couldn't wake the native shell: {error}"))
    }
}

struct Host {
    rx: Receiver<Work>,
    out: Sender<Event>,
    wake: Wake,
    cancel: CancelToken,
    stopping: Cell<bool>,
    hwnd: HWND,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static CALLBACK_FAILURE: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(crate) fn run(
    rx: Receiver<Work>,
    out: Sender<Event>,
    wake: Wake,
    signal: Signal,
    cancel: CancelToken,
) -> Result<(), String> {
    let _apartment = lucis_rover_platform::com::Apartment::sta()
        .map_err(|error| format!("Couldn't initialize the native shell apartment: {error}"))?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        lpszClassName: w!("LucisRoverShellMenuHost"),
        ..Default::default()
    };
    // SAFETY: The process-local class has a static name/callback and no borrowed class data.
    if unsafe { RegisterClassW(&class) } == 0 {
        // SAFETY: Reads the immediately preceding registration error on this thread.
        if unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(format!(
                "Couldn't register the native shell window: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    // SAFETY: The static class is registered; this thread alone owns/destroys the hidden window.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("LucisRoverShellMenuHost"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(|error| format!("Couldn't create the native shell window: {error}"))?;
    let mut scope = HostScope(Some(hwnd));
    HOST.with(|host| {
        *host.borrow_mut() = Some(Host {
            rx,
            out,
            wake,
            cancel: cancel.clone(),
            stopping: Cell::new(false),
            hwnd,
        });
    });
    let result = message_loop(&signal, &cancel);
    let cleanup = scope.close();
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}\n{cleanup}")),
    }
}

struct HostScope(Option<HWND>);

impl HostScope {
    fn close(&mut self) -> Result<(), String> {
        let Some(hwnd) = self.0.take() else {
            return Ok(());
        };
        ACTIVE.with(|active| active.borrow_mut().take());
        HOST.with(|host| host.borrow_mut().take());
        BUSY.set(false);
        // SAFETY: This scope still owns the hidden window on its creating STA thread.
        unsafe { DestroyWindow(hwnd) }
            .map_err(|error| format!("Couldn't destroy the native shell window: {error}"))
    }
}

impl Drop for HostScope {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            eprintln!("{error}");
        }
    }
}

fn message_loop(signal: &Signal, cancel: &CancelToken) -> Result<(), String> {
    loop {
        if let Some(error) = CALLBACK_FAILURE.with(|failure| failure.borrow_mut().take()) {
            return Err(error);
        }
        if cancel.is_cancelled() {
            return Ok(());
        }
        pump();
        if CALLBACK_FAILURE.with(|failure| failure.borrow().is_some()) {
            continue;
        }
        if HOST.with(|host| {
            host.borrow()
                .as_ref()
                .is_none_or(|host| host.stopping.get())
        }) {
            return Ok(());
        }
        // SAFETY: The event stays owned through this wait; this thread dispatches its own queue.
        let wait = unsafe {
            MsgWaitForMultipleObjectsEx(
                Some(&[signal.handle()]),
                100,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if wait == WAIT_FAILED {
            return Err(format!(
                "The native shell message wait failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut message = MSG::default();
        // SAFETY: The initialized buffer belongs to this thread and PM_REMOVE drains its queue.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_QUIT {
                return Err(CALLBACK_FAILURE.with(|failure| {
                    failure.borrow_mut().take().unwrap_or_else(|| {
                        "The native shell message loop stopped before shutdown.".into()
                    })
                }));
            }
            // SAFETY: The message came from this thread's queue; wndproc contains Rust panics.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if CALLBACK_FAILURE.with(|failure| failure.borrow().is_some()) {
                break;
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match catch_unwind(AssertUnwindSafe(|| {
        window_message(hwnd, msg, wparam, lparam)
    })) {
        Ok(result) => result,
        Err(payload) => {
            CALLBACK_FAILURE.with(|failure| {
                *failure.borrow_mut() = Some(format!(
                    "The native shell callback failed: {}",
                    panic_message(payload)
                ));
            });
            // SAFETY: Stops this thread's modal/message loops without unwinding through Win32.
            unsafe { PostQuitMessage(1) };
            LRESULT(0)
        }
    }
}

fn window_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if CALLBACK_FAILURE.with(|failure| failure.borrow().is_some()) {
        // SAFETY: After failure, only default window teardown/message processing is allowed.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    match msg {
        WM_APP => {
            pump();
            return LRESULT(0);
        }
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
            if let Some(menu) = ACTIVE.with(|a| a.borrow().clone()) {
                if let Ok(m3) = menu.cast::<IContextMenu3>() {
                    let mut result = LRESULT(0);
                    // SAFETY: The live STA interface receives the original native message data.
                    if unsafe { m3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)) }.is_ok()
                    {
                        return result;
                    }
                } else if let Ok(m2) = menu.cast::<IContextMenu2>()
                    // SAFETY: The live STA interface receives the original native message data.
                    && unsafe { m2.HandleMenuMsg(msg, wparam, lparam) }.is_ok()
                {
                    return LRESULT(0);
                }
            }
        }
        _ => {}
    }
    // SAFETY: Unhandled messages and their untouched parameters go to the default procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

struct PumpGuard;

impl Drop for PumpGuard {
    fn drop(&mut self) {
        BUSY.set(false);
    }
}

/// Handles queued requests. A menu's modal loop can dispatch `WM_APP` again; those wait.
fn pump() {
    if BUSY.replace(true) {
        return;
    }
    let _guard = PumpGuard;
    while let Some((request, hwnd)) = HOST.with(|h| {
        let h = h.borrow();
        let h = h.as_ref()?;
        if h.stopping.get() || h.cancel.is_cancelled() {
            return None;
        }
        match h.rx.try_recv() {
            Ok(work) => Some((work, h.hwnd)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                h.stopping.set(true);
                None
            }
        }
    }) {
        match request {
            Work::Stop => {
                HOST.with(|host| {
                    if let Some(host) = host.borrow().as_ref() {
                        host.stopping.set(true);
                    }
                });
                break;
            }
            Work::Request(id, request) => {
                if !emit(Event::Started(id))
                    || HOST.with(|host| {
                        host.borrow()
                            .as_ref()
                            .is_none_or(|host| host.cancel.is_cancelled() || host.stopping.get())
                    })
                    || CALLBACK_FAILURE.with(|failure| failure.borrow().is_some())
                {
                    break;
                }
                // SAFETY: The window and all shell interfaces stay on their owning STA thread.
                let result = unsafe { handle(hwnd, request) };
                if CALLBACK_FAILURE.with(|failure| failure.borrow().is_some()) {
                    break;
                }
                emit(Event::Returned(id, result));
            }
        }
    }
}

fn reply(r: Reply) {
    emit(Event::Reply(r));
}

fn emit(event: Event) -> bool {
    HOST.with(|h| {
        if let Some(h) = h.borrow().as_ref() {
            if let Err(lost) = h.out.send(event) {
                if let Event::Returned(_, Err(error)) = lost.0 {
                    eprintln!("The native shell owner closed before receiving: {error}");
                } else {
                    eprintln!("The native shell owner closed before receiving its progress.");
                }
                h.stopping.set(true);
                false
            } else {
                h.wake.request();
                true
            }
        } else {
            eprintln!("The native shell tried to report progress without an owner.");
            false
        }
    })
}

struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

unsafe fn context_menu(hwnd: HWND, target: &Target) -> Result<IContextMenu, String> {
    unsafe {
        match target {
            Target::Items(items) => {
                let mut pidls = Vec::new();
                for p in items {
                    let mut pidl = std::ptr::null_mut();
                    SHParseDisplayName(PCWSTR(wide(p).as_ptr()), None, &mut pidl, 0, None)
                        .map_err(|e| format!("Windows can't find \"{}\": {e}", p.display()))?;
                    pidls.push(Pidl(pidl));
                }
                let first = items.first().ok_or("Select something first.")?;
                let one_folder = items.iter().all(|p| p.parent() == first.parent());
                // Items from several folders (search results): the Desktop folder accepts
                // absolute IDs, like Explorer's search view, so one menu covers them all.
                let (folder, children): (IShellFolder, Vec<*const ITEMIDLIST>) = if one_folder {
                    (
                        SHBindToParent(pidls[0].0, None).map_err(|e| e.message())?,
                        pidls
                            .iter()
                            .map(|p| ILFindLastID(p.0) as *const _)
                            .collect(),
                    )
                } else {
                    (
                        SHGetDesktopFolder().map_err(|e| e.message())?,
                        pidls.iter().map(|p| p.0 as *const _).collect(),
                    )
                };
                folder
                    .GetUIObjectOf(hwnd, &children, None)
                    .map_err(|e| e.message())
            }
            Target::Background(dir) => {
                let item: IShellItem =
                    SHCreateItemFromParsingName(PCWSTR(wide(dir).as_ptr()), None)
                        .map_err(|e| format!("Windows can't open \"{}\": {e}", dir.display()))?;
                item.BindToHandler(None, &BHID_SFViewObject)
                    .map_err(|e| e.message())
            }
        }
    }
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

unsafe fn handle(hwnd: HWND, request: Request) -> Result<(), String> {
    unsafe {
        let (target, origin, extended, verb, at) = match request {
            Request::Menu {
                target,
                origin,
                extended,
                at,
            } => (target, origin, extended, None, at),
            Request::Verb { target, verb } => (target, None, false, Some(verb), None),
            #[cfg(test)]
            Request::Probe(work) => return work(),
        };
        let menu = context_menu(hwnd, &target)?;
        let popup = Menu(CreatePopupMenu().map_err(|e| e.message())?);
        let mut flags = CMF_NORMAL | CMF_CANRENAME;
        if extended {
            flags |= CMF_EXTENDEDVERBS;
        }
        menu.QueryContextMenu(popup.0, 0, FIRST_ID, LAST_ID, flags)
            .ok()
            .map_err(|e| e.message())?;
        let mut pt = POINT::default();
        match at {
            Some((x, y)) => {
                pt = POINT { x, y };
                let _ = ClientToScreen(crate::keyhook::main_window(), &mut pt);
            }
            None => {
                let _ = GetCursorPos(&mut pt);
            }
        }
        if let Some(verb) = verb {
            return invoke(&menu, Invoke::Verb(verb), &target, pt);
        }

        ACTIVE.with(|a| *a.borrow_mut() = Some(menu.clone()));
        apply_menu_theme();
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenuEx(
            popup.0,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
        .0 as u32;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        ACTIVE.with(|a| a.borrow_mut().take());

        if id < FIRST_ID {
            refocus_main();
            return Ok(());
        }
        let offset = id - FIRST_ID;
        let verb = command_verb(&menu, offset);
        if let Some(r) = intercept(verb.as_deref(), &target, origin.as_deref()) {
            refocus_main();
            reply(r);
            return Ok(());
        }
        invoke(&menu, Invoke::Offset(offset), &target, pt)
    }
}

fn refocus_main() {
    let main = crate::keyhook::main_window();
    if !main.is_invalid() {
        unsafe {
            let _ = SetForegroundWindow(main);
        }
        emit(Event::NudgePointer(main.0 as isize));
    }
}

/// The popup gave the window a mouse-leave, and egui ignores presses until the pointer moves
/// again, so a click without moving the mouse would be lost. Once the menu has faded out and the
/// cursor is back over the window, post a synthetic move.
pub(crate) fn nudge_pointer(main: isize, cancel: &CancelToken) -> Result<(), String> {
    let main = HWND(main as *mut _);
    for _ in 0..20 {
        if cancel.is_cancelled() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        if cancel.is_cancelled() {
            return Ok(());
        }
        // SAFETY: Normal app close retains this task until exit, keeping its main window alive.
        unsafe {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt).map_err(|error| {
                format!("Couldn't refresh the pointer after the shell menu: {error}")
            })?;
            if GetAncestor(WindowFromPoint(pt), GA_ROOT) != main {
                continue;
            }
            if !ScreenToClient(main, &mut pt).as_bool() {
                return Err(format!(
                    "Couldn't translate the pointer after the shell menu: {}",
                    std::io::Error::last_os_error()
                ));
            }
            // winit drops moves to an unchanged position, so wiggle by a pixel.
            for x in [pt.x + 1, pt.x] {
                let xy = (x as u16 as usize) | ((pt.y as u16 as usize) << 16);
                if cancel.is_cancelled() {
                    return Ok(());
                }
                PostMessageW(Some(main), WM_MOUSEMOVE, WPARAM(0), LPARAM(xy as isize)).map_err(
                    |error| format!("Couldn't refresh shell-menu pointer input: {error}"),
                )?;
            }
            return Ok(());
        }
    }
    Ok(())
}

unsafe fn command_verb(menu: &IContextMenu, offset: u32) -> Option<String> {
    let mut buf = [0u16; 128];
    unsafe {
        menu.GetCommandString(
            offset as usize,
            GCS_VERBW,
            None,
            PSTR(buf.as_mut_ptr().cast()),
            buf.len() as u32,
        )
        .ok()?;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn intercept(
    verb: Option<&str>,
    target: &Target,
    origin: Option<&std::path::Path>,
) -> Option<Reply> {
    let verb = verb?.to_ascii_lowercase();
    let cmd = match verb.as_str() {
        "cut" => Cmd::CutItems,
        "copy" => Cmd::CopyItems,
        "paste" => Cmd::Paste,
        "delete" => Cmd::Trash,
        "rename" => Cmd::Rename,
        "newfolder" => Cmd::NewFolder,
        "refresh" => Cmd::Refresh,
        "open" | "explore" | "opennewwindow" => match target {
            Target::Items(items) if items.len() == 1 && items[0].is_dir() => {
                return Some(Reply::OpenFolder(items[0].clone()));
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(Reply::Run {
        command: cmd,
        target: target.clone(),
        origin: origin.map(std::path::Path::to_path_buf),
    })
}

enum Invoke {
    Offset(u32),
    Verb(&'static str),
}

unsafe fn invoke(
    menu: &IContextMenu,
    how: Invoke,
    target: &Target,
    pt: POINT,
) -> Result<(), String> {
    let dir = match target {
        Target::Items(items) => items.first().and_then(|p| p.parent()).map(wide),
        Target::Background(d) => Some(wide(d)),
    };
    let verb_a: Vec<u8>;
    let verb_w: Vec<u16>;
    let (lp_verb, lp_verb_w) = match how {
        Invoke::Offset(o) => (
            PCSTR(o as usize as *const u8),
            PCWSTR(o as usize as *const u16),
        ),
        Invoke::Verb(v) => {
            verb_a = v.bytes().chain(Some(0)).collect();
            verb_w = v.encode_utf16().chain(Some(0)).collect();
            (PCSTR(verb_a.as_ptr()), PCWSTR(verb_w.as_ptr()))
        }
    };
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE | CMIC_MASK_NOASYNC,
        hwnd: crate::keyhook::main_window(),
        lpVerb: lp_verb,
        lpVerbW: lp_verb_w,
        lpDirectoryW: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: pt,
        ..Default::default()
    };
    match unsafe { menu.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO) } {
        Err(e) if e.code().0 == ERROR_CANCELLED => Ok(()),
        Err(e) => Err(format!(
            "Windows couldn't run that command: {}",
            e.message()
        )),
        Ok(()) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, sync::mpsc, time::Duration};

    #[test]
    fn intercepted_commands_retain_the_original_native_target_and_folder() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let origin = PathBuf::from(r"C:\owned");
        let native = origin.join(OsString::from_wide(&[0xd800, b'x' as u16]));
        let mut target = Target::Items(vec![native.clone()]);
        let replies: Vec<_> = [
            ("cut", Cmd::CutItems),
            ("copy", Cmd::CopyItems),
            ("paste", Cmd::Paste),
            ("delete", Cmd::Trash),
            ("rename", Cmd::Rename),
            ("newfolder", Cmd::NewFolder),
            ("refresh", Cmd::Refresh),
        ]
        .into_iter()
        .map(|(verb, command)| {
            (
                intercept(Some(verb), &target, Some(&origin)).unwrap(),
                command,
            )
        })
        .collect();
        if let Target::Items(paths) = &mut target {
            paths.clear();
        }
        for (reply, command) in replies {
            assert_eq!(
                reply,
                Reply::Run {
                    command,
                    target: Target::Items(vec![native.clone()]),
                    origin: Some(origin.clone()),
                }
            );
        }
    }

    #[test]
    fn native_window_callback_contains_panics_in_an_owned_child() {
        const MODE: &str = "LUCIS_ROVER_SHELL_CALLBACK_PROBE";
        const MARKER: &str = "contained native shell callback panic";
        if std::env::var_os(MODE).as_deref() == Some(std::ffi::OsStr::new("1")) {
            crate::win::suppress_critical_error_dialogs();
            let (tx, rx) = mpsc::channel();
            let (out, events) = mpsc::channel();
            let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let second_ran = ran.clone();
            assert!(
                tx.send(Work::Request(
                    1,
                    Request::Probe(Box::new(|| { panic!("injected shell callback panic") }))
                ))
                .is_ok()
            );
            assert!(
                tx.send(Work::Request(
                    2,
                    Request::Probe(Box::new(move || {
                        second_ran.store(true, Ordering::Relaxed);
                        Ok(())
                    }))
                ))
                .is_ok()
            );
            HOST.with(|host| {
                *host.borrow_mut() = Some(Host {
                    rx,
                    out,
                    wake: Wake::new(|_| {}),
                    cancel: CancelToken::default(),
                    stopping: Cell::new(false),
                    hwnd: HWND::default(),
                });
            });
            // SAFETY: The private probe has no shell objects or real windows/verbs; the
            // callback must contain the injected panic before returning through its ABI.
            unsafe {
                wndproc(HWND::default(), WM_APP, WPARAM(0), LPARAM(0));
                wndproc(HWND::default(), WM_APP, WPARAM(0), LPARAM(0));
            }
            assert!(!BUSY.get() && !ran.load(Ordering::Relaxed));
            let failure = CALLBACK_FAILURE
                .with(|failure| failure.borrow_mut().take())
                .unwrap();
            assert!(failure.contains("injected shell callback panic"));
            let events: Vec<_> = events.try_iter().collect();
            assert!(matches!(events.as_slice(), [Event::Started(1)]));
            HOST.with(|host| host.borrow_mut().take());
            println!("{MARKER}");
            return;
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "platform::shellmenu::tests::native_window_callback_contains_panics_in_an_owned_child",
            "--nocapture",
        ]).env(MODE, "1");
        let output = crate::platform::process::capture(
            &mut command,
            Duration::from_secs(15),
            None,
            64 * 1024,
        )
        .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            output.stdout,
            output.stderr
        );
        assert!(output.stdout.contains(MARKER), "{}", output.stdout);
    }

    /// Touches the real clipboard, so it only runs on request.
    #[test]
    #[ignore]
    fn one_menu_covers_items_from_several_folders() {
        let root = std::env::temp_dir().join("lr_shellmenu_test");
        let files = [
            root.join("one").join("a.txt"),
            root.join("two").join("b.txt"),
        ];
        for f in &files {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        let target = Target::Items(files.to_vec());
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let menu = context_menu(HWND::default(), &target).unwrap();
            let popup = Menu(CreatePopupMenu().unwrap());
            menu.QueryContextMenu(popup.0, 0, FIRST_ID, LAST_ID, CMF_NORMAL)
                .ok()
                .unwrap();
            invoke(&menu, Invoke::Verb("copy"), &target, POINT::default()).unwrap();
            // The shell renders the clipboard lazily; flushing makes CF_HDROP readable.
            windows::Win32::System::Ole::OleFlushClipboard().unwrap();
        }
        let (copied, cut) = crate::winops::clipboard_files().unwrap();
        assert!(!cut);
        // Compare the tails: the temp folder may come back in its long or 8.3 form.
        let tail = |p: &PathBuf| {
            p.iter()
                .rev()
                .take(2)
                .map(|s| s.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            copied.iter().map(tail).collect::<Vec<_>>(),
            files.iter().map(tail).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
