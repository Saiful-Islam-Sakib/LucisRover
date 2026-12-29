//! Owned main-window subclass and renderer-independent input capture.

use lucis_rover_core::tasks::{Wake, panic_message};
use std::{
    io,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, Ordering},
    },
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            GetKeyState, VK_CONTROL, VK_DELETE, VK_INSERT, VK_MENU, VK_SHIFT,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetWindowThreadProcessId, IsWindow, WM_DEVICECHANGE, WM_KEYDOWN, WM_NCDESTROY,
            WM_RBUTTONDOWN, WM_RBUTTONUP,
        },
    },
};

const COPY: u32 = 1;
const CUT: u32 = 2;
const PASTE: u32 = 4;
const SHIFT_DELETE: u32 = 8;
const MK_SHIFT: usize = 0x0004;

/// Shortcut bits recorded per window, so each window takes only the keys pressed in it.
static PENDING: Mutex<Vec<(isize, u32)>> = Mutex::new(Vec::new());
static DEVICE_CHANGE: AtomicBool = AtomicBool::new(false);
static SHIFT_CLICK: AtomicBool = AtomicBool::new(false);
static MAIN: AtomicIsize = AtomicIsize::new(0);

struct State {
    wake: Wake,
    attached: AtomicBool,
    failure: OnceLock<String>,
}

/// One UI-thread registration; destruction or explicit detach removes its callback.
pub struct WindowInput {
    hwnd: HWND,
    state: Arc<State>,
    reported: bool,
    _thread: PhantomData<Rc<()>>,
}

#[derive(Default)]
pub struct Keys {
    pub copy: bool,
    pub cut: bool,
    pub paste: bool,
    pub shift_delete: bool,
}

impl WindowInput {
    /// Installs on the main window, which [`main_window`] then reports.
    pub fn install(window: isize, wake: Wake) -> io::Result<Self> {
        Self::attach(window, wake, true)
    }

    /// Installs on another of this thread's windows (a second file-manager window). Its keys
    /// are recorded for that window; [`take_keys`] with its handle takes them.
    pub fn install_secondary(window: isize, wake: Wake) -> io::Result<Self> {
        Self::attach(window, wake, false)
    }

    fn attach(window: isize, wake: Wake, main: bool) -> io::Result<Self> {
        let hwnd = HWND(window as *mut _);
        // SAFETY: These queries do not dereference the supplied opaque window handle.
        let owned_here = unsafe {
            IsWindow(Some(hwnd)).as_bool()
                && GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId()
        };
        if !owned_here {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The input window must be live and belong to this UI thread.",
            ));
        }
        if main {
            MAIN.compare_exchange(0, window, Ordering::AcqRel, Ordering::Acquire)
                .map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "Another main-window input registration is still active.",
                    )
                })?;
        }
        let state = Arc::new(State {
            wake,
            attached: AtomicBool::new(true),
            failure: OnceLock::new(),
        });
        let callback = Arc::into_raw(state.clone());
        // SAFETY: The checked window belongs to this thread. One extra Arc owns callback data
        // until successful removal; both the guard and WM_NCDESTROY share that exact release.
        if !unsafe { SetWindowSubclass(hwnd, Some(subclass), subclass_id(), callback as usize) }
            .as_bool()
        {
            clear_main(hwnd);
            // SAFETY: Failed installation never transferred this extra Arc to a callback.
            drop(unsafe { Arc::from_raw(callback) });
            return Err(io::Error::other(
                "Windows couldn't install file-manager shortcut capture.",
            ));
        }
        Ok(Self {
            hwnd,
            state,
            reported: false,
            _thread: PhantomData,
        })
    }

    pub fn take_error(&mut self) -> Option<String> {
        if self.reported {
            return None;
        }
        let error = self.state.failure.get()?.clone();
        self.reported = true;
        Some(format!(
            "Native shortcut/device capture is unavailable until restart: {error}"
        ))
    }

    pub fn detach(&mut self) -> io::Result<()> {
        detach(self.hwnd, &self.state)
    }
}

impl Drop for WindowInput {
    fn drop(&mut self) {
        if let Err(error) = self.detach() {
            eprintln!(
                "Couldn't detach native input: {error}. Callback data is retained for safety."
            );
        }
    }
}

fn subclass_id() -> usize {
    subclass as *const () as usize
}

fn clear_main(hwnd: HWND) {
    if MAIN
        .compare_exchange(hwnd.0 as isize, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        discard_keys();
        DEVICE_CHANGE.store(false, Ordering::Relaxed);
        SHIFT_CLICK.store(false, Ordering::Relaxed);
    }
}

fn detach(hwnd: HWND, state: &Arc<State>) -> io::Result<()> {
    if !state.attached.load(Ordering::Acquire) {
        return Ok(());
    }
    // SAFETY: The non-Send guard/callback are on the installing UI thread. Failure retains
    // the callback's Arc so a still-installed native callback can never access freed data.
    if !unsafe { RemoveWindowSubclass(hwnd, Some(subclass), subclass_id()) }.as_bool() {
        return Err(io::Error::other(
            "Windows couldn't remove the main-window input callback.",
        ));
    }
    if state.attached.swap(false, Ordering::AcqRel) {
        clear_main(hwnd);
        // SAFETY: Successful removal ends future callbacks and releases their one original Arc.
        // A reentrant invocation and the guard each keep their own Arc until returning.
        drop(unsafe { Arc::from_raw(Arc::as_ptr(state)) });
    }
    Ok(())
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let pointer = data as *const State;
    // SAFETY: Successful installation owns an Arc until removal on this same UI thread.
    // The local Arc additionally protects data if a nested callback destroys/detaches the window.
    let state = unsafe {
        Arc::increment_strong_count(pointer);
        Arc::from_raw(pointer)
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        if message == WM_NCDESTROY {
            let result = detach(hwnd, &state);
            clear_main(hwnd);
            return result;
        }
        if state.failure.get().is_none() {
            capture(hwnd, &state, message, wparam);
        }
        Ok(())
    }));
    let failure = match result {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error.to_string()),
        Err(payload) => Some(panic_message(payload)),
    };
    if let Some(error) = failure {
        let _ = state.failure.set(error);
    }
    // SAFETY: Forward the original message exactly once, including after a contained Rust
    // failure or our WM_NCDESTROY removal, as required by the subclass chain contract.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(state))) {
        use std::io::Write;
        let _ = writeln!(
            io::stderr(),
            "Couldn't release native input callback data: {}",
            panic_message(payload)
        );
    }
    result
}

fn down(key: u16) -> bool {
    // SAFETY: This reads the calling UI thread's key state without changing global input.
    unsafe { GetKeyState(i32::from(key)) < 0 }
}

fn capture(hwnd: HWND, state: &State, message: u32, wparam: WPARAM) {
    match message {
        WM_RBUTTONDOWN | WM_RBUTTONUP => {
            SHIFT_CLICK.store(wparam.0 & MK_SHIFT != 0, Ordering::Relaxed);
        }
        WM_DEVICECHANGE => {
            DEVICE_CHANGE.store(true, Ordering::Relaxed);
            state.wake.request();
        }
        WM_KEYDOWN => {
            let bit = key_bit(
                wparam.0 as u16,
                down(VK_CONTROL.0),
                down(VK_SHIFT.0),
                down(VK_MENU.0),
            );
            if bit != 0 {
                record(hwnd.0 as isize, bit);
                state.wake.request();
            }
        }
        _ => {}
    }
}

fn key_bit(key: u16, ctrl: bool, shift: bool, alt: bool) -> u32 {
    match key {
        _ if alt => 0,
        k if k == u16::from(b'C') && ctrl && !shift => COPY,
        k if k == u16::from(b'X') && ctrl && !shift => CUT,
        k if k == u16::from(b'V') && ctrl && !shift => PASTE,
        k if k == VK_INSERT.0 && ctrl && !shift => COPY,
        k if k == VK_INSERT.0 && shift && !ctrl => PASTE,
        k if k == VK_DELETE.0 && shift && !ctrl => SHIFT_DELETE,
        _ => 0,
    }
}

pub fn main_window() -> HWND {
    HWND(MAIN.load(Ordering::Acquire) as *mut _)
}

pub fn shift_held() -> bool {
    SHIFT_CLICK.load(Ordering::Relaxed) || down(VK_SHIFT.0)
}

pub fn take_device_change() -> bool {
    DEVICE_CHANGE.swap(false, Ordering::Relaxed)
}

fn pending() -> std::sync::MutexGuard<'static, Vec<(isize, u32)>> {
    PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn record(window: isize, bit: u32) {
    let mut pending = pending();
    match pending.iter_mut().find(|(w, _)| *w == window) {
        Some((_, bits)) => *bits |= bit,
        None => pending.push((window, bit)),
    }
}

/// Takes the shortcuts pressed in `window` (its handle) since the last call.
pub fn take_keys(window: isize) -> Keys {
    let bits = {
        let mut pending = pending();
        pending
            .iter()
            .position(|(w, _)| *w == window)
            .map_or(0, |i| pending.swap_remove(i).1)
    };
    Keys {
        copy: bits & COPY != 0,
        cut: bits & CUT != 0,
        paste: bits & PASTE != 0,
        shift_delete: bits & SHIFT_DELETE != 0,
    }
}

/// Drops every recorded shortcut no window took.
pub fn discard_keys() {
    pending().clear();
}

#[cfg(test)]
mod tests;
