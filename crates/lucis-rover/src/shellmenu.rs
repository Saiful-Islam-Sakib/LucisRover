//! The native Windows shell context menu ("Show more options") and shell verbs such as
//! Properties. A dedicated STA thread owns a hidden window: the menu's modal loop runs there, and
//! the window forwards owner-draw and submenu messages so Send to, Open with and New populate.
//! Verbs we implement ourselves (cut, copy, paste, delete, rename, new folder, opening folders)
//! are handed back to the app so they keep undo and the in-app UI.

use std::{
    cell::{Cell, RefCell},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicIsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use eframe::egui;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
        },
        UI::{
            Shell::{
                BHID_SFViewObject, CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL,
                CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, Common::ITEMIDLIST,
                GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, ILFindLastID, IShellFolder,
                IShellItem, SHBindToParent, SHCreateItemFromParsingName, SHGetDesktopFolder,
                SHParseDisplayName,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
                GA_ROOT, GetAncestor, GetCursorPos, GetMessageW, HMENU, MSG, PostMessageW,
                RegisterClassW, SW_SHOWNORMAL, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON,
                TrackPopupMenuEx, TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_DRAWITEM,
                WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_MOUSEMOVE, WM_NULL, WNDCLASSW,
                WS_POPUP, WindowFromPoint,
            },
        },
    },
    core::{Interface, PCSTR, PCWSTR, PSTR, w},
};

use crate::{app::Msg, commands::Cmd};

const FIRST_ID: u32 = 1;
const LAST_ID: u32 = 0x7FFF;
const CMIC_MASK_UNICODE: u32 = 0x4000;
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
pub enum Target {
    /// Items, in one folder or spread over several (e.g. search results).
    Items(Vec<PathBuf>),
    /// The folder background: New ▸, Paste, Properties of the folder itself, ...
    Background(PathBuf),
}

pub enum Request {
    Menu {
        target: Target,
        extended: bool,
        /// Client-area pixels of the main window; `None` opens at the mouse pointer.
        at: Option<(i32, i32)>,
    },
    Verb {
        target: Target,
        verb: &'static str,
    },
}

/// What the shell menu asked the app to do instead of running a shell verb.
pub enum Reply {
    Run(Cmd),
    OpenFolder(PathBuf),
    Notice(String),
}

pub struct ShellHost {
    tx: Sender<Request>,
    hwnd: Arc<AtomicIsize>,
}

struct Host {
    rx: Receiver<Request>,
    out: Sender<Msg>,
    ctx: egui::Context,
    hwnd: HWND,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

impl ShellHost {
    pub fn start(out: Sender<Msg>, ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let hwnd = Arc::new(AtomicIsize::new(0));
        let published = hwnd.clone();
        let _ = thread::Builder::new()
            .name("shell-menu".into())
            .spawn(move || unsafe { host_thread(rx, out, ctx, published) });
        Self { tx, hwnd }
    }

    pub fn send(&self, request: Request) {
        let _ = self.tx.send(request);
        let h = self.hwnd.load(Ordering::Acquire);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(h as *mut _)), WM_APP, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe fn host_thread(
    rx: Receiver<Request>,
    out: Sender<Msg>,
    ctx: egui::Context,
    published: Arc<AtomicIsize>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: w!("LucisRoverShellMenuHost"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let Ok(hwnd) = CreateWindowExW(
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
        ) else {
            return;
        };
        HOST.with(|h| *h.borrow_mut() = Some(Host { rx, out, ctx, hwnd }));
        published.store(hwnd.0 as isize, Ordering::Release);
        pump();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP => {
            pump();
            return LRESULT(0);
        }
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
            if let Some(menu) = ACTIVE.with(|a| a.borrow().clone()) {
                if let Ok(m3) = menu.cast::<IContextMenu3>() {
                    let mut result = LRESULT(0);
                    if unsafe { m3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)) }.is_ok()
                    {
                        return result;
                    }
                } else if let Ok(m2) = menu.cast::<IContextMenu2>()
                    && unsafe { m2.HandleMenuMsg(msg, wparam, lparam) }.is_ok()
                {
                    return LRESULT(0);
                }
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Handles queued requests. A menu's modal loop can dispatch `WM_APP` again; those wait.
fn pump() {
    if BUSY.replace(true) {
        return;
    }
    while let Some((request, hwnd)) = HOST.with(|h| {
        let h = h.borrow();
        let h = h.as_ref()?;
        Some((h.rx.try_recv().ok()?, h.hwnd))
    }) {
        if let Err(e) = unsafe { handle(hwnd, request) } {
            reply(Reply::Notice(e));
        }
    }
    BUSY.set(false);
}

fn reply(r: Reply) {
    HOST.with(|h| {
        if let Some(h) = h.borrow().as_ref() {
            let _ = h.out.send(Msg::Shell(r));
            h.ctx.request_repaint();
        }
    });
}

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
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
        let (target, extended, verb, at) = match request {
            Request::Menu {
                target,
                extended,
                at,
            } => (target, extended, None, at),
            Request::Verb { target, verb } => (target, false, Some(verb), None),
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
        if let Some(r) = intercept(verb.as_deref(), &target) {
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
        let raw = main.0 as isize;
        std::thread::spawn(move || nudge_pointer(HWND(raw as *mut _)));
    }
}

/// The popup gave the window a mouse-leave, and egui ignores presses until the pointer moves
/// again, so a click without moving the mouse would be lost. Once the menu has faded out and the
/// cursor is back over the window, post a synthetic move.
fn nudge_pointer(main: HWND) {
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
            if GetAncestor(WindowFromPoint(pt), GA_ROOT) != main {
                continue;
            }
            if !ScreenToClient(main, &mut pt).as_bool() {
                return;
            }
            // winit drops moves to an unchanged position, so wiggle by a pixel.
            for x in [pt.x + 1, pt.x] {
                let xy = (x as u16 as usize) | ((pt.y as u16 as usize) << 16);
                let _ = PostMessageW(Some(main), WM_MOUSEMOVE, WPARAM(0), LPARAM(xy as isize));
            }
            return;
        }
    }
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

fn intercept(verb: Option<&str>, target: &Target) -> Option<Reply> {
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
    Some(Reply::Run(cmd))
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
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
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
