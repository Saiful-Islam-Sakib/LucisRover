//! Cooperating shell-reference and creating-thread window lifetime.

use std::{
    marker::PhantomData,
    rc::Rc,
    sync::atomic::{AtomicI32, Ordering},
};
use windows::{
    Win32::{
        Foundation::{E_NOINTERFACE, HWND, LPARAM},
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::Ime::ImmGetDefaultIMEWnd,
            Shell::{SHCreateThreadRef, SHGetThreadRef, SHSetThreadRef},
            WindowsAndMessaging::EnumThreadWindows,
        },
    },
    core::{BOOL, IUnknown, Interface},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub references: u32,
    pub windows: u32,
}

impl Waiting {
    pub fn is_empty(self) -> bool {
        self.references == 0 && self.windows == 0
    }
}

/// This non-Send guard must be polled while pumping the creating STA before close.
pub struct ShellThread {
    reference: Option<IUnknown>,
    counter: Option<Box<AtomicI32>>,
    owned: i32,
    published: bool,
    _thread: PhantomData<Rc<()>>,
}

impl ShellThread {
    pub fn new() -> Result<Self, String> {
        // SAFETY: Reads only this thread's shell slot and owns/releases any returned interface.
        match unsafe { SHGetThreadRef() } {
            Ok(_) => return Err("This thread already owns a shell thread reference.".into()),
            Err(error) if error.code() == E_NOINTERFACE => {}
            Err(error) => {
                return Err(format!(
                    "Couldn't inspect the shell thread reference: {error}"
                ));
            }
        }
        let counter = Box::new(AtomicI32::new(0));
        let address = counter.as_ptr();
        let mut owner = Self {
            reference: None,
            counter: Some(counter),
            owned: 0,
            published: false,
            _thread: PhantomData,
        };
        // SAFETY: The stable, aligned LONG lives until every native reference releases it.
        // Native thread-reference AddRef/Release accesses are interlocked, as are our reads.
        unsafe { SHCreateThreadRef(address, &mut owner.reference) }
            .map_err(|error| format!("Couldn't create the shell thread reference: {error}"))?;
        let reference = owner
            .reference
            .as_ref()
            .ok_or("Windows returned an empty shell thread reference.")?;
        // SAFETY: The creating thread owns this live interface; an existing slot was refused.
        unsafe { SHSetThreadRef(reference) }
            .map_err(|error| format!("Couldn't publish the shell thread reference: {error}"))?;
        owner.published = true;
        owner.owned = owner.count();
        if !(1..=2).contains(&owner.owned) {
            return Err("Windows returned an invalid shell thread reference count.".into());
        }
        Ok(owner)
    }

    pub fn pending(&self, host: isize) -> Result<Waiting, String> {
        let owned = if self.reference.is_some() {
            self.check_slot()?;
            self.owned
        } else {
            0
        };
        let references = self
            .count()
            .checked_sub(owned)
            .and_then(|count| u32::try_from(count).ok())
            .ok_or("The native shell thread reference count changed unexpectedly.")?;
        Ok(Waiting {
            references,
            windows: other_windows(HWND(host as *mut _)),
        })
    }

    pub fn close(&mut self) -> Result<(), String> {
        if self.reference.is_none() {
            return if self.count() == 0 {
                Ok(())
            } else {
                Err("Native shell references still require their creating thread.".into())
            };
        }
        if self.published {
            self.check_slot()?;
            if self.count() != self.owned {
                return Err("Native shell references still require their creating thread.".into());
            }
            self.unpublish()?;
        }
        self.reference.take();
        if self.count() != 0 {
            return Err("Windows retained an unconfirmed shell thread reference.".into());
        }
        Ok(())
    }

    fn count(&self) -> i32 {
        self.counter
            .as_ref()
            .map_or(0, |counter| counter.load(Ordering::Acquire))
    }

    fn check_slot(&self) -> Result<(), String> {
        // SAFETY: The returned temporary reference is released on this same creating thread.
        let current = unsafe { SHGetThreadRef() }.map_err(|error| {
            format!("The native shell thread reference is unavailable: {error}")
        })?;
        if self.reference.as_ref().map(Interface::as_raw) != Some(current.as_raw()) {
            return Err("A shell extension replaced the native thread reference.".into());
        }
        Ok(())
    }

    fn unpublish(&mut self) -> Result<(), String> {
        // SAFETY: check_slot verified our own reference on this non-Send creating thread.
        unsafe { SHSetThreadRef(None::<&IUnknown>) }
            .map_err(|error| format!("Couldn't clear the shell thread reference: {error}"))?;
        self.published = false;
        Ok(())
    }
}

impl Drop for ShellThread {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            eprintln!("{error}");
            if self.published
                && self.check_slot().is_ok()
                && let Err(error) = self.unpublish()
            {
                eprintln!("{error}");
            }
            if self.published
                && let Some(reference) = self.reference.take()
            {
                eprintln!("Retaining an unconfirmed published shell thread reference.");
                std::mem::forget(reference);
            } else {
                self.reference.take();
            }
        }
        if self.count() != 0
            && let Some(counter) = self.counter.take()
        {
            eprintln!("Retaining shell reference-count storage after incomplete native teardown.");
            Box::leak(counter);
        }
    }
}

fn other_windows(host: HWND) -> u32 {
    struct Count {
        host: HWND,
        ime: HWND,
        other: u32,
    }
    unsafe extern "system" fn count_window(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumThreadWindows synchronously retains our exclusive Count stack value.
        let count = unsafe { &mut *(data.0 as *mut Count) };
        if window != count.host && window != count.ime {
            count.other = count.other.saturating_add(1);
        }
        true.into()
    }
    // SAFETY: Windows owns this per-thread IME helper until thread exit. It is not a dialog.
    let ime = unsafe { ImmGetDefaultIMEWnd(host) };
    let mut count = Count {
        host,
        ime,
        other: 0,
    };
    // SAFETY: Only this creating thread's nonchild windows are observed; none is modified.
    // FALSE with no callbacks is the documented empty-thread result, not an API error.
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(count_window),
            LPARAM((&mut count as *mut Count) as isize),
        );
    }
    count.other
}

#[cfg(test)]
mod tests;
