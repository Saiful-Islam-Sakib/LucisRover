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

use lucis_rover_core::tasks::{CancelToken, Wake, panic_message};
use lucis_rover_platform::context_menu::ContextMenu;
pub use lucis_rover_platform::context_menu::Target;
use lucis_rover_platform::shell_thread::ShellThread;
pub(crate) use lucis_rover_platform::shell_thread::Waiting;
use windows::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT,
            WAIT_FAILED, WPARAM,
        },
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::Threading::{CreateEventW, SetEvent},
        UI::{
            Shell::{
                CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_PTINVOKE,
                CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, GCS_VERBW, IContextMenu, IContextMenu2,
                IContextMenu3, SEE_MASK_NOASYNC,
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
const MESSAGE_BATCH: usize = 256;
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
    Waiting(Result<Waiting, String>),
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
    let mut shell_thread = ShellThread::new()?;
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
    let result = message_loop(&signal, &cancel, &mut shell_thread);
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

fn stop_accepting() {
    HOST.with(|host| {
        if let Some(host) = host.borrow().as_ref() {
            host.stopping.set(true);
        }
    });
}

fn record_failure(message: String) {
    CALLBACK_FAILURE.with(|failure| {
        let mut failure = failure.borrow_mut();
        if let Some(current) = failure.as_mut() {
            if !current.contains(&message) {
                current.push('\n');
                current.push_str(&message);
            }
        } else {
            *failure = Some(message);
        }
    });
}

fn message_loop(
    signal: &Signal,
    cancel: &CancelToken,
    shell_thread: &mut ShellThread,
) -> Result<(), String> {
    let mut last_wait = None;
    let mut wait_failed = false;
    loop {
        if cancel.is_cancelled() || CALLBACK_FAILURE.with(|failure| failure.borrow().is_some()) {
            stop_accepting();
        }
        if let Err(payload) = catch_unwind(AssertUnwindSafe(pump)) {
            record_failure(format!(
                "The native shell dispatcher failed: {}",
                panic_message(payload)
            ));
            stop_accepting();
        }
        if CALLBACK_FAILURE.with(|failure| failure.borrow().is_some()) {
            stop_accepting();
        }
        if HOST.with(|host| {
            host.borrow()
                .as_ref()
                .is_none_or(|host| host.stopping.get())
        }) {
            ACTIVE.with(|active| active.borrow_mut().take());
            let hwnd = HOST.with(|host| {
                host.borrow()
                    .as_ref()
                    .map_or(0, |host| host.hwnd.0 as isize)
            });
            let holding = match shell_thread.pending(hwnd) {
                Ok(waiting) if waiting.is_empty() => {
                    if let Err(error) = shell_thread.close() {
                        record_failure(error.clone());
                        Err(error)
                    } else {
                        return CALLBACK_FAILURE.with(|failure| {
                            failure.borrow_mut().take().map_or(Ok(()), Err)
                        });
                    }
                }
                Ok(waiting) => CALLBACK_FAILURE.with(|failure| {
                    failure.borrow().as_ref().map_or(Ok(waiting), |failure| {
                        Err(format!(
                            "{failure}\nThe shell thread is retained for {} native reference(s) and {} window(s).",
                            waiting.references, waiting.windows,
                        ))
                    })
                }),
                Err(error) => CALLBACK_FAILURE.with(|failure| {
                    Err(failure.borrow().as_ref().map_or(error.clone(), |failure| {
                        format!("{failure}\n{error}")
                    }))
                }),
            };
            if last_wait.as_ref() != Some(&holding) {
                last_wait = Some(holding.clone());
                if let Err(payload) =
                    catch_unwind(AssertUnwindSafe(|| emit(Event::Waiting(holding))))
                {
                    record_failure(format!(
                        "The native shell lifetime notification failed: {}",
                        panic_message(payload)
                    ));
                }
            }
        }
        if wait_failed {
            std::thread::sleep(std::time::Duration::from_millis(100));
        } else {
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
                record_failure(format!(
                    "The native shell message wait failed: {}",
                    std::io::Error::last_os_error()
                ));
                wait_failed = true;
            }
        }
        let mut message = MSG::default();
        for _ in 0..MESSAGE_BATCH {
            // SAFETY: The initialized buffer belongs to this thread and PM_REMOVE drains its queue.
            if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                break;
            }
            if message.message == WM_QUIT {
                if !CALLBACK_FAILURE.with(|failure| failure.borrow().is_some()) {
                    record_failure("The native shell received an unexpected quit message.".into());
                }
                stop_accepting();
                continue;
            }
            // SAFETY: The message came from this thread's queue; wndproc contains Rust panics.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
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
            record_failure(format!(
                "The native shell callback failed: {}",
                panic_message(payload)
            ));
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
                stop_accepting();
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
        let prepared = ContextMenu::new(hwnd, &target)?;
        let menu = prepared.interface();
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
            return invoke(menu, Invoke::Verb(verb), &target, pt);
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
        let verb = command_verb(menu, offset);
        if let Some(r) = intercept(verb.as_deref(), &target, origin.as_deref())? {
            refocus_main();
            reply(r);
            return Ok(());
        }
        invoke(menu, Invoke::Offset(offset), &target, pt)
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
) -> Result<Option<Reply>, String> {
    let Some(verb) = verb else { return Ok(None) };
    let verb = verb.to_ascii_lowercase();
    let cmd = match verb.as_str() {
        "cut" => Cmd::CutItems,
        "copy" => Cmd::CopyItems,
        "paste" => Cmd::Paste,
        "delete" => Cmd::Trash,
        "rename" => Cmd::Rename,
        "newfolder" => Cmd::NewFolder,
        "refresh" => Cmd::Refresh,
        "open" | "explore" | "opennewwindow" => match target {
            Target::Items(items) if items.len() == 1 => {
                let metadata = std::fs::metadata(lucis_rover_core::path::os_path(&items[0]))
                    .map_err(|error| format!("Couldn't inspect the selected menu item: {error}"))?;
                return Ok(metadata
                    .is_dir()
                    .then(|| Reply::OpenFolder(items[0].clone())));
            }
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some(Reply::Run {
        command: cmd,
        target: target.clone(),
        origin: origin.map(std::path::Path::to_path_buf),
    }))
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
        Target::Items(items) => items.first().and_then(|p| p.parent()),
        Target::Background(d) => Some(d.as_path()),
    }
    .map(lucis_rover_platform::shell_path::parsing_path)
    .transpose()
    .map_err(|error| format!("Couldn't prepare the menu directory: {error}"))?;
    let verb_a: Vec<u8>;
    let verb_w: Vec<u16>;
    let (lp_verb, lp_verb_w) = match how {
        Invoke::Offset(o) => (
            PCSTR(o as usize as *const u8),
            PCWSTR(o as usize as *const u16),
        ),
        Invoke::Verb(v) => {
            if v.is_empty() || !v.is_ascii() || v.as_bytes().contains(&0) {
                return Err("The native menu verb must be nonempty ASCII without NUL.".into());
            }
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

    thread_local! {
        static RETAINED_REFERENCE: RefCell<Option<(windows::core::IUnknown, Arc<std::sync::atomic::AtomicBool>)>> =
            const { RefCell::new(None) };
    }

    unsafe extern "system" fn release_reference(_: HWND, _: u32, timer: usize, _: u32) {
        let release = RETAINED_REFERENCE.with(|reference| {
            reference
                .borrow()
                .as_ref()
                .is_some_and(|(_, release)| release.load(Ordering::Acquire))
        });
        if release {
            RETAINED_REFERENCE.with(|reference| reference.borrow_mut().take());
            // SAFETY: This callback owns the exact private creating-thread timer.
            if let Err(error) =
                unsafe { windows::Win32::UI::WindowsAndMessaging::KillTimer(None, timer) }
            {
                record_failure(format!(
                    "Couldn't stop the owned lifetime-test timer: {error}"
                ));
            }
        }
    }

    #[test]
    fn shutdown_cancellation_and_failure_retain_native_references_and_windows_in_an_owned_child() {
        use std::{sync::atomic::AtomicBool, time::Instant};
        use windows::Win32::UI::{
            Shell::SHGetThreadRef,
            WindowsAndMessaging::{SetTimer, WM_CLOSE},
        };
        const MODE: &str = "LUCIS_ROVER_SHELL_LIFETIME_PROBE";
        const MARKER: &str = "owned native shell lifetime verified";
        const TIMEOUT: Duration = Duration::from_secs(10);
        if std::env::var_os(MODE).as_deref() == Some(std::ffi::OsStr::new("1")) {
            crate::win::suppress_critical_error_dialogs();
            for trigger in 0..3 {
                for release_first in [false, true] {
                    let (tx, rx) = mpsc::channel();
                    let (out, events) = mpsc::channel();
                    let (ready, ready_rx) = mpsc::channel();
                    let release = Arc::new(AtomicBool::new(false));
                    let worker_release = release.clone();
                    let signal = Signal::new().unwrap();
                    let worker_signal = signal.clone();
                    let cancel = CancelToken::default();
                    let worker_cancel = cancel.clone();
                    assert!(
                        tx.send(Work::Request(
                            1,
                            Request::Probe(Box::new(move || {
                                // SAFETY: This private STA owns the returned reference, invisible
                                // built-in popup and timer. No shell verb or user input is invoked.
                                unsafe {
                                    let reference =
                                        SHGetThreadRef().map_err(|error| error.to_string())?;
                                    RETAINED_REFERENCE.with(|held| {
                                        *held.borrow_mut() = Some((reference, worker_release));
                                    });
                                    let window = CreateWindowExW(
                                        WINDOW_EX_STYLE(0),
                                        w!("STATIC"),
                                        w!("LucisRoverOwnedShellDialogProbe"),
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
                                    .map_err(|error| error.to_string())?;
                                    if SetTimer(None, 0, 10, Some(release_reference)) == 0 {
                                        return Err(
                                            "Couldn't create the owned lifetime-test timer.".into(),
                                        );
                                    }
                                    ready.send(window.0 as isize).unwrap();
                                }
                                Ok(())
                            }))
                        ))
                        .is_ok()
                    );
                    let worker = std::thread::spawn(move || {
                        run(rx, out, Wake::new(|_| {}), worker_signal, worker_cancel)
                    });
                    let window = ready_rx.recv_timeout(TIMEOUT).unwrap();
                    loop {
                        if let Event::Returned(1, result) = events.recv_timeout(TIMEOUT).unwrap() {
                            result.unwrap();
                            break;
                        }
                    }
                    match trigger {
                        0 => assert!(tx.send(Work::Stop).is_ok()),
                        1 => cancel.cancel(),
                        _ => assert!(
                            tx.send(Work::Request(
                                2,
                                Request::Probe(Box::new(|| {
                                    panic!("injected retained shell failure");
                                }))
                            ))
                            .is_ok()
                        ),
                    }
                    signal.notify().unwrap();
                    let expect_wait = |references, windows| {
                        let deadline = Instant::now() + TIMEOUT;
                        loop {
                            let event = events
                                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                                .unwrap();
                            match event {
                                Event::Waiting(Ok(waiting)) => {
                                    assert_ne!(trigger, 2);
                                    if waiting
                                        == (Waiting {
                                            references,
                                            windows,
                                        })
                                    {
                                        break;
                                    }
                                }
                                Event::Waiting(Err(error)) => {
                                    assert_eq!(trigger, 2, "{error}");
                                    assert!(
                                        error.contains("injected retained shell failure"),
                                        "{error}"
                                    );
                                    if error.contains(&format!(
                                        "{references} native reference(s) and {windows} window(s)"
                                    )) {
                                        break;
                                    }
                                }
                                Event::Returned(_, Err(error)) => panic!("{error}"),
                                _ => {}
                            }
                        }
                        assert!(
                            !worker.is_finished(),
                            "The shell exited while native work remained."
                        );
                    };
                    expect_wait(1, 1);
                    if release_first {
                        release.store(true, Ordering::Release);
                        expect_wait(0, 1);
                    }
                    // SAFETY: The exact invisible fixture handle belongs to our retained worker.
                    unsafe {
                        PostMessageW(Some(HWND(window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0))
                    }
                    .unwrap();
                    if !release_first {
                        expect_wait(1, 0);
                        release.store(true, Ordering::Release);
                    }
                    let deadline = Instant::now() + TIMEOUT;
                    while !worker.is_finished() {
                        assert!(
                            Instant::now() < deadline,
                            "Native shell teardown did not settle."
                        );
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    let result = worker.join().unwrap();
                    if trigger == 2 {
                        assert!(
                            result
                                .unwrap_err()
                                .contains("injected retained shell failure")
                        );
                    } else {
                        result.unwrap();
                    }
                }
            }
            println!("{MARKER}");
            return;
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "platform::shellmenu::tests::shutdown_cancellation_and_failure_retain_native_references_and_windows_in_an_owned_child",
            "--nocapture",
        ]).env(MODE, "1");
        let output = crate::platform::process::capture(
            &mut command,
            Duration::from_secs(45),
            None,
            128 * 1024,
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
                intercept(Some(verb), &target, Some(&origin))
                    .unwrap()
                    .unwrap(),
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
    fn intercepted_open_reports_inspection_failure_instead_of_dispatching_a_fallback() {
        let target = Target::Items(vec![std::path::PathBuf::from(
            "C:\\owned\\invalid\0menu-target",
        )]);
        let error = intercept(Some("open"), &target, None).err().unwrap();
        assert!(error.contains("inspect"), "{error}");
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
            let prepared = ContextMenu::new(HWND::default(), &target).unwrap();
            let menu = prepared.interface();
            let popup = Menu(CreatePopupMenu().unwrap());
            menu.QueryContextMenu(popup.0, 0, FIRST_ID, LAST_ID, CMF_NORMAL)
                .ok()
                .unwrap();
            invoke(menu, Invoke::Verb("copy"), &target, POINT::default()).unwrap();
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
