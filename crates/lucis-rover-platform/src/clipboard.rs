//! Checked file/text clipboard formats and exact native allocation ownership.

use std::{
    ffi::OsString,
    marker::PhantomData,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::NonNull,
    rc::Rc,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, GetLastError, HANDLE, HGLOBAL, HWND, SetLastError},
        Globalization::{CP_ACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize},
            Threading::GetCurrentThreadId,
        },
        UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow},
    },
    core::w,
};

const CF_HDROP: u32 = 15;
const CF_UNICODETEXT: u32 = 13;
const DROPFILES_BYTES: usize = 20;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
const MAX_PATH_UNITS: usize = 32_767;
const MAX_FILES: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sequence(u32);

pub struct Files {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
    pub sequence: Sequence,
}

/// Publishes immediate data from the registered main window's UI thread.
pub fn set_clipboard_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    let owner = checked_owner(crate::window_input::main_window())?;
    let bytes = encode_files(paths)?;
    let effect_format = drop_effect_format()?;
    let files = Memory::new(&bytes)?;
    let effect = Memory::new(&(if cut { 2u32 } else { 5u32 }).to_le_bytes())?;
    let clipboard = Clipboard::open(Some(owner))?;
    let result = empty().and_then(|()| {
        publish_formats(files, effect, effect_format, |format, memory| {
            // SAFETY: The clipboard is open with a checked non-NULL owner. Each
            // unlocked movable block remains owned here until this call succeeds.
            unsafe { SetClipboardData(format, Some(HANDLE(memory.0))) }
                .map(|_| ())
                .map_err(|error| format!("Couldn't publish clipboard format {format}: {error}"))
        })
        .map_err(|error| {
            format!("{error} Previous clipboard contents were cleared; only part of the new data may be available.")
        })
    });
    clipboard.finish(result)
}

pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    let owner = checked_owner(crate::window_input::main_window())?;
    let bytes = encode_text(text)?;
    let mut memory = Memory::new(&bytes)?;
    let clipboard = Clipboard::open(Some(owner))?;
    let result = empty()
        .and_then(|()| {
            // SAFETY: This same-thread clipboard scope owns a checked window;
            // the movable allocation remains owned until Windows accepts it.
            unsafe { SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0.0))) }
                .map_err(|error| format!("Couldn't publish clipboard text: {error}"))?;
            memory.0 = HGLOBAL::default();
            Ok(())
        })
        .map_err(|error: String| {
            format!(
                "{error} Previous clipboard contents were cleared; the requested text was not copied."
            )
        });
    clipboard.finish(result)
}

pub fn clipboard_has_files() -> bool {
    // SAFETY: This format query neither borrows nor changes clipboard data.
    unsafe { IsClipboardFormatAvailable(CF_HDROP) }.is_ok()
}

pub fn clipboard_files() -> Result<Option<Files>, String> {
    let clipboard = Clipboard::open(None)?;
    let result = read_files();
    clipboard.finish(result)
}

/// Copied files become quoted PowerShell paths, preserving apostrophes.
pub fn clipboard_text() -> Result<Option<String>, String> {
    let clipboard = Clipboard::open(None)?;
    let result = (|| {
        if let Some(files) = read_files()? {
            return quoted_paths(&files.paths).map(Some);
        }
        read_optional(CF_UNICODETEXT, MAX_TEXT_BYTES)?
            .map(|bytes| decode_text(&bytes))
            .transpose()
    })();
    clipboard.finish(result)
}

/// A completed Cut must never clear a subsequently copied clipboard.
pub fn clear_clipboard(expected: Sequence) -> Result<bool, String> {
    let clipboard = Clipboard::open(None)?;
    let result = current_sequence().and_then(|current| clear_if_current(expected, current, empty));
    clipboard.finish(result)
}

fn clear_if_current(
    expected: Sequence,
    current: Sequence,
    clear: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if expected != current {
        return Ok(false);
    }
    clear().map(|()| true)
}

fn read_files() -> Result<Option<Files>, String> {
    let Some(bytes) = read_optional(CF_HDROP, MAX_BYTES)? else {
        return Ok(None);
    };
    let paths = decode_files(&bytes)?;
    let effect = read_optional(drop_effect_format()?, 1024)?;
    let cut = effect
        .as_deref()
        .map(decode_effect)
        .transpose()?
        .unwrap_or(false);
    Ok(Some(Files {
        paths,
        cut,
        sequence: current_sequence()?,
    }))
}

fn read_optional(format: u32, limit: usize) -> Result<Option<Vec<u8>>, String> {
    // SAFETY: The calling scope retains an open clipboard on this thread.
    if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
        return Ok(None);
    }
    // SAFETY: The calling clipboard guard stays open until the native block is
    // locked, bounded, copied and unlocked. System-owned data is never freed here.
    let handle = unsafe { GetClipboardData(format) }
        .map_err(|error| format!("Couldn't read clipboard format {format}: {error}"))?;
    read_memory(HGLOBAL(handle.0), limit).map(Some)
}

fn current_sequence() -> Result<Sequence, String> {
    // SAFETY: The caller holds the open clipboard, including any delayed rendering.
    let sequence = unsafe { GetClipboardSequenceNumber() };
    if sequence == 0 {
        Err("Windows couldn't identify the current clipboard revision.".into())
    } else {
        Ok(Sequence(sequence))
    }
}

fn checked_owner(owner: HWND) -> Result<HWND, String> {
    // SAFETY: These native queries validate the opaque handle without dereferencing it.
    let owned_here = unsafe {
        !owner.0.is_null()
            && IsWindow(Some(owner)).as_bool()
            && GetWindowThreadProcessId(owner, None) == GetCurrentThreadId()
    };
    if !owned_here {
        return Err("File copying needs the live file-manager window on its UI thread.".into());
    }
    Ok(owner)
}

fn drop_effect_format() -> Result<u32, String> {
    // SAFETY: The registered format name is static, terminated UTF-16.
    let format = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) };
    if format == 0 {
        Err(format!(
            "Couldn't register the file clipboard format: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(format)
    }
}

fn empty() -> Result<(), String> {
    // SAFETY: Only a scope holding this thread's open clipboard calls this function.
    unsafe { EmptyClipboard() }.map_err(|error| format!("Couldn't clear the clipboard: {error}"))
}

struct Clipboard {
    open: bool,
    _thread: PhantomData<Rc<()>>,
}

impl Clipboard {
    fn open(owner: Option<HWND>) -> Result<Self, String> {
        let mut attempts = 0;
        loop {
            // SAFETY: An optional owner has been checked on this thread; None is
            // used only for reads/clearing, never for publishing new data.
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => {
                    return Ok(Self {
                        open: true,
                        _thread: PhantomData,
                    });
                }
                Err(error) => {
                    attempts += 1;
                    if attempts == 10 {
                        return Err(format!(
                            "Another program is using the clipboard, or Windows couldn't open it: {error}"
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }

    fn close(&mut self) -> Result<(), String> {
        // SAFETY: This non-Send guard owns exactly one successful same-thread open.
        unsafe { CloseClipboard() }
            .map_err(|error| format!("Couldn't close the clipboard: {error}"))?;
        self.open = false;
        Ok(())
    }

    fn finish<T>(mut self, result: Result<T, String>) -> Result<T, String> {
        retain_cleanup(result, self.close())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        if self.open
            && let Err(error) = self.close()
        {
            eprintln!("{error}");
        }
    }
}

// Keep native zero-success contracts: their generated Result projections treat
// GlobalFree's NULL and GlobalUnlock's final FALSE as errors.
mod native {
    use windows::Win32::Foundation::HGLOBAL;
    windows::core::link!("kernel32.dll" "system" fn GlobalFree(memory: HGLOBAL) -> HGLOBAL);
    windows::core::link!("kernel32.dll" "system" fn GlobalUnlock(memory: HGLOBAL) -> windows::core::BOOL);
}

struct Memory(HGLOBAL);

impl Memory {
    fn new(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err("The clipboard allocation is empty or exceeds 64 MiB.".into());
        }
        // SAFETY: A positive bounded movable allocation is immediately owned by this guard.
        let memory = Self(
            unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) }
                .map_err(|error| format!("Couldn't allocate clipboard data: {error}"))?,
        );
        let locked = Locked::new(memory.0, MAX_BYTES)?;
        let result = if bytes.len() > locked.len {
            Err("Windows returned an undersized clipboard allocation.".into())
        } else {
            // SAFETY: This new private allocation is uniquely owned, locked and
            // bounds-checked. The independent source stays live through the copy.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), locked.pointer.as_ptr(), bytes.len())
            };
            Ok(())
        };
        locked.finish(result)?;
        Ok(memory)
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: Only untransferred allocations reach Drop; all mappings have
            // been released. Native failure retains memory and is explicitly logged.
            let remaining = unsafe { native::GlobalFree(self.0) };
            if !remaining.0.is_null() {
                eprintln!(
                    "Couldn't free owned clipboard memory: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
    }
}

struct Locked {
    handle: HGLOBAL,
    pointer: NonNull<u8>,
    len: usize,
    active: bool,
    _thread: PhantomData<Rc<()>>,
}

impl Locked {
    fn new(handle: HGLOBAL, limit: usize) -> Result<Self, String> {
        // SAFETY: Callers retain either their private allocation or the open
        // system clipboard until this same-thread mapping is released.
        let pointer =
            NonNull::new(unsafe { GlobalLock(handle) }.cast::<u8>()).ok_or_else(|| {
                format!(
                    "Couldn't lock clipboard data: {}",
                    std::io::Error::last_os_error()
                )
            })?;
        let mut locked = Self {
            handle,
            pointer,
            len: 0,
            active: true,
            _thread: PhantomData,
        };
        // SAFETY: The live mapping pins this allocation throughout size inspection/copy.
        locked.len = unsafe { GlobalSize(handle) };
        if locked.len == 0 || locked.len > limit {
            return locked.finish(Err(format!(
                "The clipboard format has an invalid or oversized allocation (limit {limit} bytes)."
            )));
        }
        Ok(locked)
    }

    fn unlock(&mut self) -> Result<(), String> {
        // SAFETY: Clears/captures only this thread's immediate native last-error
        // slot and releases exactly the one mapping owned by this guard.
        let (still_locked, error) = unsafe {
            SetLastError(ERROR_SUCCESS);
            let result = native::GlobalUnlock(self.handle);
            (result.as_bool(), GetLastError())
        };
        if !still_locked && error != ERROR_SUCCESS {
            return Err(format!(
                "Couldn't unlock clipboard data: {}",
                std::io::Error::from_raw_os_error(error.0 as i32)
            ));
        }
        self.active = false;
        Ok(())
    }

    fn finish<T>(mut self, result: Result<T, String>) -> Result<T, String> {
        retain_cleanup(result, self.unlock())
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        if self.active
            && let Err(error) = self.unlock()
        {
            eprintln!("{error}");
        }
    }
}

fn read_memory(handle: HGLOBAL, limit: usize) -> Result<Vec<u8>, String> {
    let locked = Locked::new(handle, limit)?;
    // SAFETY: GlobalSize bounds this locked live allocation, and the snapshot
    // owns its independent bytes before the clipboard/mapping can close.
    let bytes = unsafe { std::slice::from_raw_parts(locked.pointer.as_ptr(), locked.len) }.to_vec();
    locked.finish(Ok(bytes))
}

fn publish_formats(
    mut files: Memory,
    mut effect: Memory,
    effect_format: u32,
    mut publish: impl FnMut(u32, HGLOBAL) -> Result<(), String>,
) -> Result<(), String> {
    for (format, memory) in [(CF_HDROP, &mut files), (effect_format, &mut effect)] {
        publish(format, memory.0)?;
        memory.0 = HGLOBAL::default();
    }
    Ok(())
}

fn retain_cleanup<T>(result: Result<T, String>, cleanup: Result<(), String>) -> Result<T, String> {
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}; {cleanup}")),
    }
}

fn encode_files(paths: &[PathBuf]) -> Result<Vec<u8>, String> {
    if paths.is_empty() || paths.len() > MAX_FILES {
        return Err(format!("Select between one and {MAX_FILES} files to copy."));
    }
    let mut bytes = vec![0; DROPFILES_BYTES];
    bytes[..4].copy_from_slice(&(DROPFILES_BYTES as u32).to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    for path in paths {
        if !path.is_absolute() || path.as_os_str().encode_wide().any(|unit| unit == 0) {
            return Err("Clipboard file paths must be absolute and contain no NUL.".into());
        }
        let path = lucis_rover_core::path::os_path(path);
        let units: Vec<_> = path.as_os_str().encode_wide().collect();
        if !path.is_absolute()
            || units.is_empty()
            || units.len() > MAX_PATH_UNITS
            || units.contains(&0)
        {
            return Err(
                "Clipboard file paths must be absolute, NUL-free and at most 32,767 UTF-16 units."
                    .into(),
            );
        }
        let additional = (units.len() + 1) * 2;
        if bytes.len().saturating_add(additional).saturating_add(2) > MAX_BYTES {
            return Err("The file clipboard exceeds 64 MiB.".into());
        }
        bytes.extend(units.into_iter().chain([0]).flat_map(u16::to_le_bytes));
    }
    bytes.extend([0, 0]);
    Ok(bytes)
}

fn encode_text(text: &str) -> Result<Vec<u8>, String> {
    if text.contains('\0') {
        return Err("Clipboard text must not contain NUL.".into());
    }
    let units = text.encode_utf16().count();
    let bytes = units
        .checked_add(1)
        .and_then(|count| count.checked_mul(2))
        .filter(|length| *length <= MAX_TEXT_BYTES)
        .ok_or("Clipboard text exceeds 8 MiB.")?;
    let mut encoded = Vec::with_capacity(bytes);
    encoded.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    Ok(encoded)
}

fn decode_files(bytes: &[u8]) -> Result<Vec<PathBuf>, String> {
    if bytes.len() < DROPFILES_BYTES || bytes.len() > MAX_BYTES {
        return Err("The clipboard file list has an invalid header or exceeds 64 MiB.".into());
    }
    let offset = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let wide = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) != 0;
    let payload = bytes
        .get(offset..)
        .filter(|_| offset >= DROPFILES_BYTES)
        .ok_or("The clipboard file-list offset is outside its allocation.")?;
    let units: Vec<u16> = if wide {
        if !offset.is_multiple_of(2) {
            return Err("The clipboard UTF-16 file-list offset is misaligned.".into());
        }
        payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect()
    } else {
        let end = payload
            .windows(2)
            .position(|pair| pair == [0, 0])
            .ok_or("The clipboard ANSI file list has no double terminator.")?;
        let payload = &payload[..end + 2];
        // SAFETY: Explicit bounded byte/output slices include both terminators;
        // invalid input fails rather than substituting a different native path.
        let length = unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, payload, None) };
        if length <= 0 {
            return Err(format!(
                "Couldn't decode the ANSI file clipboard: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut units = vec![0u16; length as usize];
        // SAFETY: The same bounded bytes and exact reported output capacity remain live.
        if unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, payload, Some(&mut units)) }
            != length
        {
            return Err(format!(
                "Couldn't decode the ANSI file clipboard: {}",
                std::io::Error::last_os_error()
            ));
        }
        units
    };
    let mut paths = Vec::new();
    let mut start = 0;
    loop {
        let tail = &units[start..];
        let end = tail
            .iter()
            .position(|&unit| unit == 0)
            .ok_or("The clipboard file list is missing its double terminator.")?;
        if end == 0 {
            if start == 0 && tail.get(1) != Some(&0) {
                return Err(
                    "The empty clipboard file list is missing its double terminator.".into(),
                );
            }
            return Ok(paths);
        }
        if end > MAX_PATH_UNITS || paths.len() == MAX_FILES {
            return Err("The clipboard file list exceeds its path/count limits.".into());
        }
        let path = PathBuf::from(OsString::from_wide(&tail[..end]));
        if !path.is_absolute() {
            return Err("The clipboard file list contains a relative or virtual path.".into());
        }
        paths.push(path);
        start += end + 1;
    }
}

fn decode_effect(bytes: &[u8]) -> Result<bool, String> {
    let value = bytes
        .get(..4)
        .ok_or("The clipboard drop effect is shorter than a DWORD.")?;
    let effect = u32::from_le_bytes(value.try_into().unwrap());
    Ok(effect & 2 != 0 && effect & 1 == 0)
}

fn decode_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_TEXT_BYTES {
        return Err("Clipboard text exceeds 8 MiB.".into());
    }
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .ok_or("Clipboard text has no terminator inside its allocation.")?;
    String::from_utf16(&units[..end]).map_err(|_| {
        "Clipboard text contains invalid UTF-16 and cannot be pasted losslessly.".into()
    })
}

fn quoted_paths(paths: &[PathBuf]) -> Result<String, String> {
    paths
        .iter()
        .map(|path| {
            let path = path
                .to_str()
                .ok_or("A clipboard filename cannot be represented losslessly as terminal text.")?;
            Ok(format!("'{}'", path.replace('\'', "''")))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(|paths| paths.join(" "))
}

#[cfg(test)]
mod tests;
